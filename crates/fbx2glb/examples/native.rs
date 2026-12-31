//! Writes a GLB with all animations, picked as the browser version does, to be compared.

use std::io::Write as _;

use fbx2glb::{Format, Pick, Source, merge};

fn main() {
    let path = std::env::args().nth(1).expect("a file");
    let bytes = std::fs::read(&path).expect("the file");
    let source = Source::read("file", &bytes).unwrap_or_else(|_| std::process::exit(1));
    let picks: Vec<Pick> = (0..source.clips().len())
        .map(|clip| Pick {
            source: &source,
            clip,
            name: source.clips()[clip].name.clone(),
        })
        .collect();
    let model = merge(&source, &picks).unwrap_or_else(|_| std::process::exit(1));
    let glb = model.to_bytes(Format::Glb).expect("a GLB");
    std::io::stdout().write_all(&glb).expect("written");
}
