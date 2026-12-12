use super::*;

const DD2: u32 = 251211553;
const WILDS: u32 = 241106027;
/// Pragmata's and MH Stories 3's, compressed; Onimusha's, not.
const SHARED: u32 = 251111100;
const RGBA8: u32 = 0x1C;

/// A 4×2 RGBA8 texture with two mips; pixel `i` of mip `m` is `[m, i, 0, 255]`.
fn pixels(level: usize) -> Vec<u8> {
    let count = if level == 0 { 8 } else { 2 };
    (0..count).flat_map(|i| [level as u8, i as u8, 0, 255]).collect()
}

fn header(version: u32) -> Vec<u8> {
    let mut bytes = Vec::new();
    bytes.extend(b"TEX\0");
    bytes.extend(version.to_le_bytes());
    bytes.extend(4u16.to_le_bytes());
    bytes.extend(2u16.to_le_bytes());
    bytes.extend(1u16.to_le_bytes());
    bytes.extend([1, 2 * MipEntry::SIZE as u8]);
    bytes.extend(RGBA8.to_le_bytes());
    bytes.extend((-1i32).to_le_bytes());
    bytes.extend(0u32.to_le_bytes());
    bytes.extend(1u32.to_le_bytes());
    bytes.extend([0; 8]);
    bytes
}

/// Each mip stored plainly, its rows padded to `pitch` bytes.
fn plain(version: u32, pitch: usize) -> Vec<u8> {
    let rows: Vec<Vec<u8>> = (0..2)
        .map(|level| {
            let (width, _) = if level == 0 { (4, 2) } else { (2, 1) };
            pixels(level)
                .chunks(width * 4)
                .flat_map(|row| {
                    let mut padded = row.to_vec();
                    padded.resize(pitch.max(row.len()), 0xEE);
                    padded
                })
                .collect()
        })
        .collect();
    let mut bytes = header(version);
    let mut offset = bytes.len() + 2 * MipEntry::SIZE;
    for (level, data) in rows.iter().enumerate() {
        let row = if level == 0 { 16 } else { 8 };
        let entry = MipEntry { offset: offset as u64, scanline_length: pitch.max(row) as u32, uncompressed_size: data.len() as u32 };
        bytes.extend(entry.as_bytes());
        offset += data.len();
    }
    rows.iter().for_each(|data| bytes.extend(data));
    bytes
}

/// Mip 0 GDeflate-compressed and mip 1 stored as it is, behind their compression headers.
fn gdeflate(version: u32) -> Vec<u8> {
    let stored = [gdf::GDfCompressor::new(gdeflate::CompressionLevel::Level4).unwrap().compress(&pixels(0)).unwrap(), pixels(1)];
    let mut bytes = header(version);
    let start = bytes.len() + 2 * MipEntry::SIZE;
    let mut offset = start;
    for (level, row) in [(0, 16), (1, 8)] {
        let size = pixels(level).len();
        bytes.extend(MipEntry { offset: offset as u64, scanline_length: row, uncompressed_size: size as u32 }.as_bytes());
        offset += size;
    }
    let mut at = 0;
    for data in &stored {
        bytes.extend((data.len() as u32).to_le_bytes());
        bytes.extend((at as u32).to_le_bytes());
        at += data.len();
    }
    stored.iter().for_each(|data| bytes.extend(data));
    bytes
}

fn read(bytes: Vec<u8>) -> Tex {
    Tex::from_bytes(bytes).unwrap()
}

fn assert_pixels(tex: &Tex) {
    assert_eq!(tex.mip(0, 0).unwrap().as_ref(), pixels(0));
    assert_eq!(tex.mip(0, 1).unwrap().as_ref(), pixels(1));
}

#[test]
fn a_plain_version_reads_each_mip_where_its_entry_says() {
    let tex = read(plain(DD2, 0));
    assert_eq!(tex.layout, Layout::Plain);
    assert!(tex.header.has_streaming());
    assert_pixels(&tex);
}

#[test]
fn rows_lose_the_padding_they_are_stored_with() {
    let tex = read(plain(DD2, 256));
    assert_pixels(&tex);
    #[cfg(feature = "image")]
    {
        let image = tex.to_rgba_image(1).unwrap();
        assert_eq!((image.width(), image.height()), (2, 1));
        assert_eq!(image.into_raw(), pixels(1));
    }
}

#[test]
fn compressed_mips_and_stored_ones_both_read() {
    let tex = read(gdeflate(WILDS));
    assert!(matches!(tex.layout, Layout::GDeflate(_)));
    assert_pixels(&tex);

    let plain = read(tex.decompressed().unwrap().as_bytes().to_vec());
    assert_eq!(plain.layout, Layout::Plain);
    assert_pixels(&plain);
}

#[test]
fn a_version_shared_by_compressed_and_plain_games_reads_either() {
    assert!(matches!(read(gdeflate(SHARED)).layout, Layout::GDeflate(_)));
    let plain = read(plain(SHARED, 0));
    assert_eq!(plain.layout, Layout::Plain);
    assert_pixels(&plain);
}

#[test]
fn the_header_writes_back_as_read() {
    let bytes = gdeflate(WILDS);
    let header = TexHeader::from_reader(&mut io::Cursor::new(&bytes)).unwrap();
    assert_eq!(header.as_bytes().unwrap(), bytes[..40]);
}

#[test]
fn picks_the_largest_mip_within_a_size() {
    let tex = read(plain(DD2, 0));
    assert_eq!((tex.level_within(4), tex.level_within(3), tex.level_within(1)), (0, 1, 1));
}
