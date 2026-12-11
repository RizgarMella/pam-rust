//! Where the time goes when streaming a plans file: reading the xml into
//! elements, turning elements into people, and writing people back out.
//! `cargo run --release --example profile -- plans.xml`
use pam::read::ReadMatsimOptions;
use pam::vehicles::VehicleManager;
use std::time::Instant;

fn main() -> pam::Result<()> {
    let path = std::env::args().nth(1).expect("a plans file");
    let t = Instant::now();
    let mut n = 0usize;
    pam::xml::for_each_element(&path, "person", |_| {
        n += 1;
        Ok(())
    })?;
    let elements = t.elapsed().as_secs_f64();
    let opts = ReadMatsimOptions::default().household_key("hid");
    let t = Instant::now();
    let mut manager = VehicleManager::new();
    pam::stream::stream_matsim_households(&path, &opts, &indexmap::IndexMap::new(), &mut manager, |_| Ok(()))?;
    let people = t.elapsed().as_secs_f64();
    let t = Instant::now();
    let out = std::env::temp_dir().join("pam-profile.xml");
    let mut writer = pam::write::Writer::new(&out.to_string_lossy(), Some("hid"), None, false, None)?;
    let mut manager = VehicleManager::new();
    pam::stream::stream_matsim_households(&path, &opts, &indexmap::IndexMap::new(), &mut manager, |mut hh| {
        writer.add_hh(&mut hh)
    })?;
    writer.close()?;
    let all = t.elapsed().as_secs_f64();
    let _ = std::fs::remove_file(out);
    println!("{n} people");
    println!("xml to elements          {elements:6.2} s");
    println!("elements to people       {:6.2} s", people - elements);
    println!("people to xml and write  {:6.2} s", all - people);
    Ok(())
}
