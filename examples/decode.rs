//! Decodes every tex file under a folder: prints what each holds and writes its mip that fits in 512 pixels as PNG.
//!
//! `cargo run --example decode -- <folder> <output folder>`

use std::path::{Path, PathBuf};

use re_tex::tex::Tex;

fn main() {
    let mut args = std::env::args().skip(1);
    let (Some(input), Some(output)) = (args.next(), args.next()) else {
        eprintln!("usage: decode <folder> <output folder>");
        std::process::exit(2);
    };
    std::fs::create_dir_all(&output).unwrap();
    let mut files = Vec::new();
    collect(Path::new(&input), &mut files);
    let (mut ok, mut failed) = (0, 0);
    for path in files {
        let name = path.strip_prefix(&input).unwrap().display().to_string();
        match decode(&path, Path::new(&output)) {
            Ok(summary) => {
                ok += 1;
                println!("ok   {name}  {summary}");
            }
            Err(error) => {
                failed += 1;
                println!("FAIL {name}  {error}");
            }
        }
    }
    println!("{ok} decoded, {failed} failed");
}

fn collect(dir: &Path, files: &mut Vec<PathBuf>) {
    for entry in std::fs::read_dir(dir).unwrap().flatten() {
        let path = entry.path();
        if path.is_dir() {
            collect(&path, files);
        } else if path.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.contains(".tex.")) {
            files.push(path);
        }
    }
}

fn decode(path: &Path, output: &Path) -> re_tex::error::Result<String> {
    let tex = Tex::from_bytes(std::fs::read(path)?)?;
    let level = tex.level_within(512);
    let image = tex.to_rgba_image(level)?;
    let stem = path.file_name().unwrap().to_string_lossy().replace('.', "_");
    let streamed = if path.components().any(|c| c.as_os_str().eq_ignore_ascii_case("streaming")) { "_streaming" } else { "" };
    image.save(output.join(format!("{stem}{streamed}.png"))).map_err(std::io::Error::other)?;
    let layout = match tex.layout {
        re_tex::tex::Layout::Plain => "plain",
        re_tex::tex::Layout::GDeflate(_) => "gdeflate",
    };
    Ok(format!(
        "v{} {}x{} {:?} {} mips, {layout}, streaming={} -> mip {level} {}x{}",
        tex.header.version,
        tex.header.width,
        tex.header.height,
        tex.header.format,
        tex.mip_count(),
        tex.header.has_streaming(),
        image.width(),
        image.height(),
    ))
}
