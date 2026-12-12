use std::borrow::Cow;
use std::io::{self, Write as _};

use byteorder::{LE, ReadBytesExt, WriteBytesExt};
use ddsfile::{AlphaMode, D3D10ResourceDimension, DataFormat as _, Dds, DxgiFormat, NewDxgiParams};
use num_traits::FromPrimitive;

use crate::error::{Error, Result};
use crate::format::TexFormat;
use crate::gdf;

/// The RE3 build of the legacy header carries a date for a version.
const RE3_VERSION: u32 = 190820018;

/// Versions whose texture data is stored as it is. Every other version past the legacy ones may hold GDeflate data,
/// which the file itself confirms: MH Wilds (241106027), RE9 (250813143), Pragmata and MH Stories 3 (251111100) do;
/// Onimusha keeps 251111100 uncompressed, and a version not known yet is checked the same way.
const PLAIN_VERSIONS: &[u32] = &[
    28,        // MH Rise
    30,        // RE8
    34,        // RE2/3 RT
    35,        // RE7 RT
    143221013, // RE4, SF6
    240606151, // Dead Rising
    240701001, // Onimusha 2
    241101895, // SF6 (as RE Mesh Editor lists it)
    760230703, // DD2 (old)
    251211553, // DD2
];

#[derive(Debug, Clone, better_default::Default)]
pub struct TexHeader {
    pub magic: [u8; 4],
    pub version: u32,
    pub width: u16,
    pub height: u16,
    pub depth: u16,
    pub mipmap_count: u8,
    pub tex_count: u8,
    pub mipmap_header_size: u8,
    #[default(TexFormat::Bc7Unorm)]
    pub format: TexFormat,
    pub swizzle_control: i32,
    pub cubemap_marker: u32,
    /// Bit 0: the full-size mips are in the same path under `streaming/`. Bits 7–12: the texture type; bits 13–15:
    /// how many mips the streamed copy adds.
    pub flags: u32,
    // swizzle data
    pub swizzle_height_depth: u8,
    pub swizzle_width: u8,
    null1: u16,
    seven: u16,
    one: u16,
}

impl TexHeader {
    const MAGIC: [u8; 4] = [0x54, 0x45, 0x58, 0x00];

    pub fn from_reader<R>(reader: &mut R) -> Result<Self>
    where
        R: io::Read,
    {
        let mut this = TexHeader::default();
        reader.read_exact(&mut this.magic)?;
        if this.magic != Self::MAGIC {
            return Err(Error::NotTexFile);
        }

        this.version = reader.read_u32::<LE>()?;
        this.width = reader.read_u16::<LE>()?;
        this.height = reader.read_u16::<LE>()?;
        this.depth = reader.read_u16::<LE>()?;

        if this.is_modern() {
            this.tex_count = reader.read_u8()?;
            this.mipmap_header_size = reader.read_u8()?;
            this.mipmap_count = this.mipmap_header_size / MipEntry::SIZE as u8;
        } else {
            this.mipmap_count = reader.read_u8()?;
            this.tex_count = reader.read_u8()?;
        }

        let format_var = reader.read_u32::<LE>()?;
        let format =
            TexFormat::from_repr(format_var).ok_or(Error::UnsupportedTexFormat(format_var))?;
        this.format = format;
        this.swizzle_control = reader.read_i32::<LE>()?;
        this.cubemap_marker = reader.read_u32::<LE>()?;
        this.flags = reader.read_u32::<LE>()?;

        if this.version > 27 && this.version != RE3_VERSION {
            // swizzle data
            this.swizzle_height_depth = reader.read_u8()?;
            this.swizzle_width = reader.read_u8()?;
            this.null1 = reader.read_u16::<LE>()?;
            this.seven = reader.read_u16::<LE>()?;
            this.one = reader.read_u16::<LE>()?;
        }

        Ok(this)
    }

    pub fn as_bytes(&self) -> Result<Vec<u8>> {
        let buf: Vec<u8> = Vec::new();
        let mut writer = io::Cursor::new(buf);

        writer.write_all(&Self::MAGIC)?;
        writer.write_u32::<LE>(self.version)?;
        writer.write_u16::<LE>(self.width)?;
        writer.write_u16::<LE>(self.height)?;
        writer.write_u16::<LE>(self.depth)?;

        if self.is_modern() {
            writer.write_u8(self.tex_count)?;
            writer.write_u8(self.mipmap_header_size)?;
        } else {
            writer.write_u8(self.mipmap_count)?;
            writer.write_u8(self.tex_count)?;
        }

        writer.write_u32::<LE>(self.format as u32)?;
        writer.write_i32::<LE>(self.swizzle_control)?;
        writer.write_u32::<LE>(self.cubemap_marker)?;
        writer.write_u32::<LE>(self.flags)?;

        if self.version > 27 && self.version != RE3_VERSION {
            writer.write_u8(self.swizzle_height_depth)?;
            writer.write_u8(self.swizzle_width)?;
            writer.write_u16::<LE>(self.null1)?;
            writer.write_u16::<LE>(self.seven)?;
            writer.write_u16::<LE>(self.one)?;
        }

        Ok(writer.into_inner())
    }

    /// The header of RE7 and the first RE2, DMC5 and RE3 builds lists mips before images; later ones the reverse.
    fn is_modern(&self) -> bool {
        self.version > 11 && self.version != RE3_VERSION
    }

    /// Whether the full-size mips are in a copy of this file under `streaming/`.
    pub fn has_streaming(&self) -> bool {
        self.flags & 1 != 0
    }

    /// The size of mip `level`.
    pub fn mip_size(&self, level: usize) -> (u32, u32) {
        let at = |size: u16| (size as u32 >> level).max(1);
        (at(self.width), at(self.height))
    }
}

#[repr(C)]
#[derive(Debug, Clone)]
pub struct MipEntry {
    /// Where the mip starts in the file, as stored uncompressed.
    pub offset: u64,
    /// The bytes of a row of pixels or blocks, padding included.
    pub scanline_length: u32,
    pub uncompressed_size: u32,
}

impl MipEntry {
    const SIZE: usize = size_of::<MipEntry>();

    pub fn from_reader<R>(reader: &mut R) -> Result<Self>
    where
        R: io::Read,
    {
        Ok(Self {
            offset: reader.read_u64::<LE>()?,
            scanline_length: reader.read_u32::<LE>()?,
            uncompressed_size: reader.read_u32::<LE>()?,
        })
    }

    pub fn as_bytes(&self) -> [u8; Self::SIZE] {
        let mut bytes = [0; Self::SIZE];
        bytes[..8].copy_from_slice(&self.offset.to_le_bytes());
        bytes[8..12].copy_from_slice(&self.scanline_length.to_le_bytes());
        bytes[12..].copy_from_slice(&self.uncompressed_size.to_le_bytes());
        bytes
    }
}

/// Where one mip's GDeflate data is, from the end of these headers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CompressionInfo {
    pub compressed_size: u32,
    pub compressed_offset: u32,
}

impl CompressionInfo {
    const SIZE: usize = 8;
}

/// How a file stores its texture data.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Layout {
    /// Each mip where its `MipEntry` says.
    Plain,
    /// A `CompressionInfo` per mip where the first mip would start, then the data they point into. A level may be
    /// stored as it is, which its data's missing GDeflate magic tells.
    GDeflate(Vec<CompressionInfo>),
}

/// A tex file read into memory; a mip is decompressed and unpadded only when asked for.
#[derive(Debug, Clone)]
pub struct Tex {
    pub header: TexHeader,
    /// Per image, its mips from the largest.
    pub mips: Vec<MipEntry>,
    pub layout: Layout,
    data: Vec<u8>,
}

/// The GDeflate stream magic: the stream id 4 and its complement.
const GDEFLATE_MAGIC: [u8; 2] = [0x04, 0xFB];

impl Tex {
    pub fn from_reader<R>(reader: &mut R) -> Result<Self>
    where
        R: io::Read,
    {
        let mut data = Vec::new();
        reader.read_to_end(&mut data)?;
        Self::from_bytes(data)
    }

    pub fn from_bytes(data: Vec<u8>) -> Result<Self> {
        let mut reader = io::Cursor::new(&data);
        let header = TexHeader::from_reader(&mut reader)?;
        let count = header.mipmap_count as usize * header.tex_count as usize;
        let mips = (0..count).map(|_| MipEntry::from_reader(&mut reader)).collect::<Result<Vec<_>>>()?;
        let layout = Self::layout_of(&header, &mips, &data);
        Ok(Self { header, mips, layout, data })
    }

    /// Reads the GDeflate headers where a version may have them, and keeps them only if they describe the file:
    /// some games store a GDeflate version uncompressed.
    fn layout_of(header: &TexHeader, mips: &[MipEntry], data: &[u8]) -> Layout {
        let version = header.version;
        let may_compress = header.is_modern() && !PLAIN_VERSIONS.contains(&version);
        let Some(first) = mips.first().filter(|_| may_compress) else { return Layout::Plain };
        let start = first.offset as usize;
        let infos: Option<Vec<CompressionInfo>> = (0..mips.len())
            .map(|i| {
                let at = start.checked_add(i * CompressionInfo::SIZE)?;
                let bytes = data.get(at..at + CompressionInfo::SIZE)?;
                Some(CompressionInfo {
                    compressed_size: u32::from_le_bytes(bytes[..4].try_into().unwrap()),
                    compressed_offset: u32::from_le_bytes(bytes[4..].try_into().unwrap()),
                })
            })
            .collect();
        let Some(infos) = infos else { return Layout::Plain };
        let data_start = start + mips.len() * CompressionInfo::SIZE;
        let fits = |info: &CompressionInfo| {
            info.compressed_size > 0
                && data_start + info.compressed_offset as usize + info.compressed_size as usize <= data.len()
        };
        let consistent = infos.first().is_some_and(|info| info.compressed_offset == 0)
            && infos.iter().all(fits)
            && infos.windows(2).all(|pair| pair[1].compressed_offset >= pair[0].compressed_offset + pair[0].compressed_size);
        if consistent {
            Layout::GDeflate(infos)
        } else {
            Layout::Plain
        }
    }

    pub fn mip_count(&self) -> usize {
        self.header.mipmap_count as usize
    }

    /// The images of an array texture, or the faces of a cube map.
    pub fn image_count(&self) -> usize {
        self.header.tex_count as usize
    }

    fn mip_index(&self, image: usize, level: usize) -> Result<usize> {
        if image >= self.image_count() || level >= self.mip_count() {
            return Err(Error::Internal(format!("no mip {level} of image {image}")));
        }
        Ok(image * self.mip_count() + level)
    }

    /// Mip `level` of `image` as stored, decompressed: rows keep their padding.
    pub fn stored_mip(&self, image: usize, level: usize) -> Result<Cow<'_, [u8]>> {
        let index = self.mip_index(image, level)?;
        let entry = &self.mips[index];
        let size = entry.uncompressed_size as usize;
        let bytes = match &self.layout {
            Layout::Plain => {
                let start = entry.offset as usize;
                let range = start..start.checked_add(size).ok_or_else(|| out_of_bounds(index))?;
                Cow::Borrowed(self.data.get(range).ok_or_else(|| out_of_bounds(index))?)
            }
            Layout::GDeflate(infos) => {
                let info = infos[index];
                let start = self.mips[0].offset as usize + infos.len() * CompressionInfo::SIZE + info.compressed_offset as usize;
                let stored = &self.data[start..start + info.compressed_size as usize];
                if stored.starts_with(&GDEFLATE_MAGIC) {
                    Cow::Owned(gdf::GDfDecompressor::new()?.decompress(stored)?)
                } else {
                    Cow::Borrowed(stored)
                }
            }
        };
        if bytes.len() < size {
            return Err(Error::InvalidTexData(format!("mip {index} has {} bytes of {size}", bytes.len())));
        }
        Ok(bytes)
    }

    /// Mip `level` of `image`, decompressed, its rows without the padding the engine aligns them to: what a DDS
    /// holds for the mip.
    pub fn mip(&self, image: usize, level: usize) -> Result<Cow<'_, [u8]>> {
        if self.header.swizzle_control == 1 {
            return Err(Error::Unimplemented("swizzled textures".to_string()));
        }
        if self.header.depth > 1 {
            return Err(Error::Unimplemented("volume textures".to_string()));
        }
        let index = self.mip_index(image, level)?;
        let format = self.dxgi_format()?;
        let (width, height) = self.header.mip_size(level);
        let row = format.get_pitch(width).ok_or(Error::UnsupportedTexFormat(self.header.format as u32))? as usize;
        let rows = height.div_ceil(format.get_pitch_height()) as usize;
        let pitch = (self.mips[index].scanline_length as usize).max(row);
        let stored = self.stored_mip(image, level)?;
        if stored.len() < pitch * (rows - 1) + row {
            return Err(Error::InvalidTexData(format!("mip {index} is short of {rows} rows of {pitch} bytes")));
        }
        if pitch == row {
            return Ok(match stored {
                Cow::Borrowed(bytes) => Cow::Borrowed(&bytes[..row * rows]),
                Cow::Owned(mut bytes) => {
                    bytes.truncate(row * rows);
                    Cow::Owned(bytes)
                }
            });
        }
        Ok(Cow::Owned(stored.chunks(pitch).take(rows).flat_map(|line| &line[..row]).copied().collect()))
    }

    fn dxgi_format(&self) -> Result<DxgiFormat> {
        DxgiFormat::from_u32(self.header.format as u32).ok_or(Error::UnsupportedTexFormat(self.header.format as u32))
    }

    /// The file as read.
    pub fn as_bytes(&self) -> &[u8] {
        &self.data
    }

    /// The file with every mip stored uncompressed, which any version reads.
    pub fn decompressed(&self) -> Result<Tex> {
        let Layout::GDeflate(_) = self.layout else { return Ok(self.clone()) };
        let start = self.mips[0].offset as usize;
        let mut data = self.data[..start].to_vec();
        let mut mips = self.mips.clone();
        for index in 0..mips.len() {
            let (image, level) = (index / self.mip_count(), index % self.mip_count());
            let bytes = self.stored_mip(image, level)?;
            mips[index].offset = data.len() as u64;
            data.extend_from_slice(&bytes[..mips[index].uncompressed_size as usize]);
        }
        let table = TexHeader::as_bytes(&self.header)?.len();
        for (index, mip) in mips.iter().enumerate() {
            let at = table + index * MipEntry::SIZE;
            data[at..at + MipEntry::SIZE].copy_from_slice(&mip.as_bytes());
        }
        Ok(Tex { header: self.header.clone(), mips, layout: Layout::Plain, data })
    }

    /// The first image as a DDS, with mips `0..mipmap_count`.
    pub fn to_dds(&self, mipmap_count: usize) -> Result<Dds> {
        if mipmap_count == 0 || mipmap_count > self.mip_count() {
            return Err(Error::Internal("mipmap_count is out of range".to_string()));
        }
        let mut dds = self.new_dds(self.header.width as u32, self.header.height as u32, mipmap_count)?;
        for level in 0..mipmap_count {
            dds.data.extend_from_slice(&self.mip(0, level)?);
        }
        Ok(dds)
    }

    fn new_dds(&self, width: u32, height: u32, mipmap_levels: usize) -> Result<Dds> {
        Ok(Dds::new_dxgi(NewDxgiParams {
            height,
            width,
            depth: None,
            format: self.dxgi_format()?,
            mipmap_levels: Some(mipmap_levels as u32),
            array_layers: None,
            caps2: None,
            is_cubemap: false,
            resource_dimension: D3D10ResourceDimension::Texture2D,
            alpha_mode: AlphaMode::Unknown,
        })?)
    }

    /// Mip `level` of the first image, decoded; only that mip is read.
    #[cfg(feature = "image")]
    pub fn to_rgba_image(&self, level: usize) -> Result<image::RgbaImage> {
        let (width, height) = self.header.mip_size(level);
        let mut dds = self.new_dds(width, height, 1)?;
        dds.data = self.mip(0, level)?.into_owned();
        Ok(image_dds::image_from_dds(&dds, 0)?)
    }

    /// The largest mip, of the first image, that fits in `max` by `max` (the smallest when none does).
    pub fn level_within(&self, max: u32) -> usize {
        (0..self.mip_count())
            .find(|&level| {
                let (width, height) = self.header.mip_size(level);
                width <= max && height <= max
            })
            .unwrap_or(self.mip_count().saturating_sub(1))
    }
}

fn out_of_bounds(index: usize) -> Error {
    Error::InvalidTexData(format!("mip {index} lies past the end of the file"))
}

#[cfg(test)]
mod tests;
