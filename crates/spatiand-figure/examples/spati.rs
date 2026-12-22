//! Spati, the assistant's own figure, as a file to look at in another program:
//! `cargo run -p spatiand-figure --example spati -- spati.glb`.

fn main() {
    let path = std::env::args().nth(1).unwrap_or_else(|| "spati.glb".into());
    let bytes = spatiand_figure::spati::glb();
    std::fs::write(&path, &bytes).expect("the file could not be written");
    let f = spatiand_figure::spati::figure();
    let points: usize = f.parts.iter().map(|p| p.positions.len()).sum();
    let faces: usize = f.parts.iter().map(|p| p.indices.len() / 3).sum();
    println!("{path}: {} KB, {} parts, {points} points, {faces} triangles, {} animations", bytes.len() >> 10, f.parts.len(), f.skeleton.clips.len());
}
