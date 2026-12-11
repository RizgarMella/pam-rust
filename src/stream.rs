//! Streaming over large plans files without holding the population.
//!
//! Most operations on very large populations only ever need one household
//! at a time. These helpers read a MATSim plans file household by household
//! so that memory use stays flat however large the file is.
//!
//! Households can only be streamed if each one's persons are adjacent in
//! the file (as they are in files written by this package). [`scan`] checks
//! that cheaply up front. When they are not, [`regroup_households`] rewrites
//! the file with each household's persons together, working through
//! temporary files on disk in chunks of a chosen size, so that the result
//! can be streamed.
use crate::core::{Household, Person};
use crate::error::{PamError, Result};
use crate::read::matsim::get_attributes_from_person;
use crate::read::matsim::{ReadMatsimOptions, stream_matsim_persons};
use crate::value::{Attributes, Value};
use crate::vehicles::VehicleManager;
use crate::xml::{XmlWriter, for_each_element};
use indexmap::IndexMap;
use std::hash::{Hash, Hasher};
use std::io::{BufReader, BufWriter, Read, Write};

/// What a first pass over one or more plans files found.
#[derive(Debug, Clone, Default)]
pub struct ScanInfo {
    /// Number of households.
    pub households: usize,
    /// Number of people.
    pub persons: usize,
    /// True if every household id appears as one unbroken run of persons,
    /// across all the files scanned. Only then can households be streamed.
    pub streamable: bool,
}

pub(crate) fn hash_of(s: &str) -> u64 {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    s.hash(&mut h);
    h.finish()
}

/// The id of the household a person belongs to: the text of their household
/// attribute, or their own id if they have none.
fn identity(person: &Person, opts: &ReadMatsimOptions) -> String {
    match household_key(person, opts) {
        Some(v) => v.to_text(),
        None => person.pid.clone(),
    }
}

fn household_key(person: &Person, opts: &ReadMatsimOptions) -> Option<Value> {
    opts.household_key.as_ref().and_then(|k| person.attributes.get(k)).filter(|v| v.is_present()).cloned()
}

/// Count households and persons and check whether households can be streamed.
/// Plans are not parsed; memory use is 8 bytes per household.
pub fn scan(paths: &[String], opts: &ReadMatsimOptions) -> Result<ScanInfo> {
    scan_in(paths, opts, &std::env::temp_dir())
}

/// As [`scan`], putting any temporary files in `scratch`. Ids are checked in
/// memory up to four million households; beyond that they are sorted on
/// disk (8 bytes a household), so memory does not grow with the population.
pub fn scan_in(paths: &[String], opts: &ReadMatsimOptions, scratch: &std::path::Path) -> Result<ScanInfo> {
    let mut light = opts.clone();
    light.leg_route = false;
    light.leg_attributes = false;
    light.keep_non_selected = false;
    light.simplify_pt_trips = false;
    light.crop = false;
    light.autocomplete = false;
    light.skip_plans = true;
    let mut info = ScanInfo { streamable: true, ..Default::default() };
    let mut seen = SeenIds::new(scratch);
    for path in paths {
        let mut current: Option<u64> = None;
        let mut manager = VehicleManager::new();
        stream_matsim_persons(path, &light, &IndexMap::<String, Attributes>::new(), &mut manager, |person| {
            info.persons += 1;
            let h = hash_of(&identity(&person, opts));
            if current != Some(h) {
                current = Some(h);
                seen.push(h)?;
            }
            Ok(())
        })?;
    }
    let (distinct, repeated) = seen.finish()?;
    // repeated: a household id came back after other households (or, very rarely, two ids hash alike)
    info.households = distinct;
    info.streamable = !repeated;
    Ok(info)
}

/// Stream households from a plans file, calling `f` with each as soon as it
/// is complete. Consecutive persons with the same household key form a
/// household; without a key every person is their own household.
///
/// Only equivalent to reading the whole population when [`scan`] reports the
/// input as streamable.
pub fn stream_matsim_households<F>(
    plans_path: &str,
    opts: &ReadMatsimOptions,
    attributes: &IndexMap<String, Attributes>,
    vehicles_manager: &mut VehicleManager,
    mut f: F,
) -> Result<()>
where
    F: FnMut(Household) -> Result<()>,
{
    let weight = opts.weight;
    let mut current: Option<Household> = None;
    stream_matsim_persons(plans_path, opts, attributes, vehicles_manager, |person| {
        let key = household_key(&person, opts);
        let hid = key.as_ref().map(|v| v.to_text()).unwrap_or_else(|| person.pid.clone());
        let map_key = identity(&person, opts);
        if let Some(hh) = current.as_mut().filter(|h| h.hid == map_key) {
            hh.add(person);
            return Ok(());
        }
        if let Some(done) = current.take() {
            f(done)?;
        }
        let mut hh = Household::new(hid);
        if let Some(v) = key.filter(|v| !matches!(v, Value::Str(_))) {
            hh.hid_attribute = Some(v);
        }
        hh.hh_freq = Some(weight);
        hh.add(person);
        current = Some(hh);
        Ok(())
    })?;
    if let Some(done) = current.take() {
        f(done)?;
    }
    Ok(())
}

/// Household ids (as hashes) seen at the start of each run of people, checked
/// for any that come back. Held in memory while they are few, sorted on disk
/// in pieces once they are many.
pub(crate) struct SeenIds {
    buffer: Vec<u64>,
    spills: Vec<std::fs::File>,
    scratch: std::path::PathBuf,
    /// Ids held in memory before a sorted piece is written to disk.
    limit: usize,
}

/// Ids held in memory before a sorted piece is written to disk (32 MB).
const SEEN_IN_MEMORY: usize = 4 * 1024 * 1024;

impl SeenIds {
    pub(crate) fn new(scratch: &std::path::Path) -> SeenIds {
        SeenIds { buffer: Vec::new(), spills: Vec::new(), scratch: scratch.to_path_buf(), limit: SEEN_IN_MEMORY }
    }

    pub(crate) fn push(&mut self, id: u64) -> Result<()> {
        self.buffer.push(id);
        if self.buffer.len() >= self.limit { self.spill() } else { Ok(()) }
    }

    /// Write the ids held as one sorted piece on disk.
    fn spill(&mut self) -> Result<()> {
        self.buffer.sort_unstable();
        std::fs::create_dir_all(&self.scratch)?;
        // a file with no name, removed by the system when closed
        let mut out = BufWriter::new(tempfile::tempfile_in(&self.scratch)?);
        for id in &self.buffer {
            out.write_all(&id.to_le_bytes())?;
        }
        let file = out.into_inner().map_err(|e| PamError::Io(e.to_string()))?;
        self.spills.push(file);
        self.buffer.clear();
        Ok(())
    }

    /// The number of different ids, and whether any was seen more than once.
    pub(crate) fn finish(mut self) -> Result<(usize, bool)> {
        if self.spills.is_empty() {
            let pushed = self.buffer.len();
            self.buffer.sort_unstable();
            self.buffer.dedup();
            return Ok((self.buffer.len(), self.buffer.len() != pushed));
        }
        // merge the sorted pieces, looking at each id next to its neighbours
        self.spill()?;
        let mut pieces = Vec::new();
        for mut file in self.spills {
            std::io::Seek::rewind(&mut file)?;
            pieces.push(BufReader::with_capacity(64 * 1024, file));
        }
        let next = |piece: &mut BufReader<std::fs::File>| -> Result<Option<u64>> {
            let mut bytes = [0u8; 8];
            match piece.read_exact(&mut bytes) {
                Ok(()) => Ok(Some(u64::from_le_bytes(bytes))),
                Err(e) if e.kind() == std::io::ErrorKind::UnexpectedEof => Ok(None),
                Err(e) => Err(e.into()),
            }
        };
        let mut heap = std::collections::BinaryHeap::new();
        for (i, piece) in pieces.iter_mut().enumerate() {
            if let Some(id) = next(piece)? {
                heap.push(std::cmp::Reverse((id, i)));
            }
        }
        let (mut distinct, mut repeated, mut last) = (0usize, false, None);
        while let Some(std::cmp::Reverse((id, i))) = heap.pop() {
            if last == Some(id) {
                repeated = true;
            } else {
                distinct += 1;
                last = Some(id);
            }
            if let Some(id) = next(&mut pieces[i])? {
                heap.push(std::cmp::Reverse((id, i)));
            }
        }
        Ok((distinct, repeated))
    }
}

/// What [`regroup_households`] did.
#[derive(Debug, Clone, Default)]
pub struct RegroupInfo {
    /// Number of households written.
    pub households: usize,
    /// Number of people written.
    pub persons: usize,
    /// Number of temporary chunk files used.
    pub chunks: usize,
    /// Size of the largest chunk (bytes): the most held in memory at once.
    pub largest_chunk_bytes: u64,
}

/// Most temporary files kept open at once.
const MAX_CHUNKS: u64 = 512;

/// Write a length and then that many bytes.
fn frame_write(out: &mut impl Write, bytes: &[u8]) -> Result<()> {
    out.write_all(&(bytes.len() as u32).to_le_bytes())?;
    out.write_all(bytes)?;
    Ok(())
}

/// Read what [`frame_write`] wrote. `None` at the end of the file.
fn frame_read(input: &mut impl Read) -> Result<Option<Vec<u8>>> {
    let mut len = [0u8; 4];
    match input.read_exact(&mut len) {
        Ok(()) => {}
        Err(e) if e.kind() == std::io::ErrorKind::UnexpectedEof => return Ok(None),
        Err(e) => return Err(e.into()),
    }
    let mut bytes = vec![0u8; u32::from_le_bytes(len) as usize];
    input.read_exact(&mut bytes)?;
    Ok(Some(bytes))
}

fn corrupt() -> PamError {
    PamError::InvalidValue("corrupt regrouping chunk".into())
}

/// Rewrite a MATSim (v12) plans file so that each household's persons are
/// next to each other, without holding the population in memory.
///
/// Households come out in the order they first appear in the input, and
/// persons keep their order within a household: the order the population
/// would have if it were read whole.
///
/// Nothing is kept in memory for each household, so the memory needed does
/// not grow with the population. The work is done on disk in three passes:
///
/// 1. every person is copied to one of several chunk files in `scratch_dir`,
///    chosen from their household id, so a household's people all land in
///    the same chunk;
/// 2. each chunk is loaded on its own, its people are put together by
///    household, and it is written back as a list of households in order of
///    first appearance;
/// 3. the chunks are merged, always taking the household that appeared
///    first, into `output`.
///
/// `chunk_bytes` is the target size of a chunk and so of the memory used
/// (about 2.5 times the chunk, while it is being grouped). With more than
/// 512 chunks' worth of input the chunks grow instead of multiplying.
/// Temporary space of about twice the size of the uncompressed input is
/// needed while the output is written, and is removed afterwards.
pub fn regroup_households(
    input: &str,
    output: &str,
    opts: &ReadMatsimOptions,
    chunk_bytes: u64,
    scratch_dir: &str,
) -> Result<RegroupInfo> {
    if opts.version != 12 {
        return Err(PamError::InvalidInput("Regrouping households needs MATSim version 12 plans.".into()));
    }
    // estimate the uncompressed size of the input
    let mut size = std::fs::metadata(input).map_err(|e| PamError::Io(format!("{input}: {e}")))?.len().max(1);
    if crate::xml::is_gzip_path(input) {
        size *= 20;
    }
    let chunks = size.div_ceil(chunk_bytes.max(1)).clamp(1, MAX_CHUNKS) as usize;

    // removed, with everything in it, when this goes out of scope
    std::fs::create_dir_all(scratch_dir)?;
    let scratch = tempfile::Builder::new().prefix(".pam-regroup-").tempdir_in(scratch_dir)?;
    let dir = scratch.path();

    let mut info = RegroupInfo { chunks, ..Default::default() };
    spread_by_household(input, opts, chunks, dir, &mut info)?;
    let mut grouped: Vec<std::path::PathBuf> = Vec::new();
    for chunk in 0..chunks {
        group_chunk(dir, chunk_path(dir, chunk), chunk_bytes, 1, &mut grouped, &mut info)?;
    }
    merge_chunks(output, &grouped)?;
    Ok(info)
}

fn chunk_path(dir: &std::path::Path, i: usize) -> std::path::PathBuf {
    dir.join(format!("chunk-{i}"))
}

/// Pass 1: copy every person, with their position in the input and their
/// household id, to the chunk their household id belongs to.
fn spread_by_household(
    input: &str,
    opts: &ReadMatsimOptions,
    chunks: usize,
    dir: &std::path::Path,
    info: &mut RegroupInfo,
) -> Result<()> {
    let mut files: Vec<Option<BufWriter<std::fs::File>>> = (0..chunks).map(|_| None).collect();
    for_each_element(input, "person", |e| {
        let (pid, attributes) = get_attributes_from_person(e)?;
        let key = opts.household_key.as_ref().and_then(|k| attributes.get(k)).filter(|v| v.is_present());
        let hid = match key {
            Some(v) => v.to_text(),
            None => pid,
        };
        let chunk = (hash_of(&hid) % chunks as u64) as usize;
        if files[chunk].is_none() {
            let file = std::fs::File::create(chunk_path(dir, chunk))?;
            files[chunk] = Some(BufWriter::with_capacity(32 * 1024, file));
        }
        let out = files[chunk].as_mut().unwrap();
        out.write_all(&(info.persons as u64).to_le_bytes())?;
        frame_write(out, hid.as_bytes())?;
        frame_write(out, e.to_pretty_string().as_bytes())?;
        info.persons += 1;
        Ok(())
    })?;
    for file in files.iter_mut().flatten() {
        file.flush()?;
    }
    Ok(())
}

/// A person in a chunk: their position in the input, their household id and their xml.
type ChunkPerson = (u64, Vec<u8>, Vec<u8>);

/// Read the next person of a chunk: their position in the input, their
/// household id and their xml. `None` at the end of the chunk.
fn read_person(reader: &mut impl Read) -> Result<Option<ChunkPerson>> {
    let mut position = [0u8; 8];
    match reader.read_exact(&mut position) {
        Ok(()) => {}
        Err(e) if e.kind() == std::io::ErrorKind::UnexpectedEof => return Ok(None),
        Err(e) => return Err(e.into()),
    }
    let hid = frame_read(reader)?.ok_or_else(corrupt)?;
    let person = frame_read(reader)?.ok_or_else(corrupt)?;
    Ok(Some((u64::from_le_bytes(position), hid, person)))
}

/// Pass 2: load one chunk, put its people together by household, and write
/// the households back in the order they first appeared. Each is written as
/// the position of its first person, its number of people, then the people.
///
/// The number of chunks was chosen from an estimate of the input's size. If
/// a chunk has come out much bigger than wanted (a compressed input can
/// expand more than expected), it is first split again, on a different part
/// of the household id's hash, and the pieces are grouped one by one.
fn group_chunk(
    dir: &std::path::Path,
    path: std::path::PathBuf,
    chunk_bytes: u64,
    depth: u32,
    grouped: &mut Vec<std::path::PathBuf>,
    info: &mut RegroupInfo,
) -> Result<()> {
    let Ok(file) = std::fs::File::open(&path) else { return Ok(()) };
    let size = file.metadata()?.len();
    if size > chunk_bytes.saturating_mul(2) && depth <= 3 {
        let pieces = size.div_ceil(chunk_bytes.max(1)).clamp(2, MAX_CHUNKS) as usize;
        let piece_path = |i: usize| std::path::PathBuf::from(format!("{}-{i}", path.display()));
        let mut files: Vec<Option<BufWriter<std::fs::File>>> = (0..pieces).map(|_| None).collect();
        let mut reader = BufReader::with_capacity(256 * 1024, file);
        while let Some((position, hid, person)) = read_person(&mut reader)? {
            // a different part of the hash from the one that chose this chunk
            let hash = hash_of(std::str::from_utf8(&hid).map_err(|_| corrupt())?).rotate_right(16 * depth);
            let piece = (hash % pieces as u64) as usize;
            if files[piece].is_none() {
                files[piece] = Some(BufWriter::with_capacity(32 * 1024, std::fs::File::create(piece_path(piece))?));
            }
            let out = files[piece].as_mut().unwrap();
            out.write_all(&position.to_le_bytes())?;
            frame_write(out, &hid)?;
            frame_write(out, &person)?;
        }
        for file in files.iter_mut().flatten() {
            file.flush()?;
        }
        drop(files);
        drop(reader);
        std::fs::remove_file(&path)?;
        info.chunks += pieces - 1;
        for piece in 0..pieces {
            group_chunk(dir, piece_path(piece), chunk_bytes, depth + 1, grouped, info)?;
        }
        return Ok(());
    }
    info.largest_chunk_bytes = info.largest_chunk_bytes.max(size);
    let mut reader = BufReader::with_capacity(256 * 1024, file);
    // people arrive in input order, so households are met in order of first appearance
    let mut households: IndexMap<Vec<u8>, (u64, Vec<Vec<u8>>)> = IndexMap::new();
    while let Some((position, hid, person)) = read_person(&mut reader)? {
        households.entry(hid).or_insert_with(|| (position, Vec::new())).1.push(person);
    }
    drop(reader);
    std::fs::remove_file(&path)?;
    info.households += households.len();
    let grouped_path = dir.join(format!("grouped-{}", grouped.len()));
    let mut out = BufWriter::with_capacity(256 * 1024, std::fs::File::create(&grouped_path)?);
    grouped.push(grouped_path);
    for (first, people) in households.values() {
        out.write_all(&first.to_le_bytes())?;
        out.write_all(&(people.len() as u32).to_le_bytes())?;
        for person in people {
            frame_write(&mut out, person)?;
        }
    }
    out.flush()?;
    Ok(())
}

/// Pass 3: merge the grouped chunks into the output, always taking next the
/// household whose first person came earliest in the input.
fn merge_chunks(output: &str, grouped: &[std::path::PathBuf]) -> Result<()> {
    let mut out = XmlWriter::create(output)?;
    out.declaration()?;
    out.raw("<!DOCTYPE population SYSTEM \"http://matsim.org/files/dtd/population_v6.dtd\">\n")?;
    out.start("population", &[])?;

    let mut readers: Vec<BufReader<std::fs::File>> = Vec::new();
    for path in grouped {
        readers.push(BufReader::with_capacity(16 * 1024, std::fs::File::open(path)?));
    }
    // the position of the first person of the next household in a chunk
    let next = |reader: &mut BufReader<std::fs::File>| -> Result<Option<u64>> {
        let mut position = [0u8; 8];
        match reader.read_exact(&mut position) {
            Ok(()) => Ok(Some(u64::from_le_bytes(position))),
            Err(e) if e.kind() == std::io::ErrorKind::UnexpectedEof => Ok(None),
            Err(e) => Err(e.into()),
        }
    };
    let mut heap = std::collections::BinaryHeap::new();
    for (i, reader) in readers.iter_mut().enumerate() {
        if let Some(first) = next(reader)? {
            heap.push(std::cmp::Reverse((first, i)));
        }
    }
    while let Some(std::cmp::Reverse((_, i))) = heap.pop() {
        let reader = &mut readers[i];
        let mut count = [0u8; 4];
        reader.read_exact(&mut count)?;
        for _ in 0..u32::from_le_bytes(count) {
            let person = frame_read(reader)?.ok_or_else(corrupt)?;
            out.raw(std::str::from_utf8(&person).map_err(|_| corrupt())?)?;
        }
        if let Some(first) = next(reader)? {
            heap.push(std::cmp::Reverse((first, i)));
        }
    }
    out.end("population")?;
    out.finish()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Ids are counted and repeats found the same way whether they fit in
    /// memory or are sorted on disk in pieces.
    #[test]
    fn seen_ids_agree_in_memory_and_on_disk() {
        let scratch = std::env::temp_dir();
        let check = |ids: &[u64]| {
            let mut in_memory = SeenIds::new(&scratch);
            let mut on_disk = SeenIds::new(&scratch);
            on_disk.limit = 7;
            for id in ids {
                in_memory.push(*id).unwrap();
                on_disk.push(*id).unwrap();
            }
            assert!(!on_disk.spills.is_empty() || ids.len() < 7);
            let result = in_memory.finish().unwrap();
            assert_eq!(result, on_disk.finish().unwrap());
            result
        };
        let unique: Vec<u64> = (0..1000u64).map(|i| i.wrapping_mul(0x9E37_79B9_7F4A_7C15)).collect();
        assert_eq!(check(&unique), (1000, false));
        // one id comes back much later, in a different piece
        let mut returning = unique.clone();
        returning.push(unique[3]);
        assert_eq!(check(&returning), (1000, true));
        assert_eq!(check(&[]), (0, false));
        assert_eq!(check(&[5, 5]), (1, true));
    }
}
