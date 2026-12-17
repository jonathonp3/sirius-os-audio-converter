use std::path::Path;
use std::sync::Arc;

use anyhow::{Context, Result, bail};
use lofty::config::WriteOptions;
use lofty::file::{AudioFile, TaggedFile, TaggedFileExt};
use lofty::picture::{MimeType, Picture, PictureType};
use lofty::probe::Probe;
use lofty::tag::items::Timestamp;
use lofty::tag::{Accessor, ItemKey, Tag};

use crate::ffprobe::SourceInfo;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TagValues {
    pub title: String,
    pub artist: String,
    pub album: String,
    pub album_artist: String,
    pub track: String,
    pub disc: String,
    pub date: String,
    pub genre: String,
    pub composer: String,
    pub comment: String,
}

impl TagValues {
    pub fn from_source_info(info: &SourceInfo) -> Self {
        Self {
            title: info.title.clone().unwrap_or_default(),
            artist: info.artist.clone().unwrap_or_default(),
            album: info.album.clone().unwrap_or_default(),
            ..Self::default()
        }
    }

    pub fn trim_whitespace(&mut self) {
        for field in Field::ALL {
            let value = field.get_mut(self);
            *value = value.trim().to_string();
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Field {
    Title,
    Artist,
    Album,
    AlbumArtist,
    Track,
    Disc,
    Date,
    Genre,
    Composer,
    Comment,
}

impl Field {
    pub const ALL: [Self; 10] = [
        Self::Title,
        Self::Artist,
        Self::Album,
        Self::AlbumArtist,
        Self::Track,
        Self::Disc,
        Self::Date,
        Self::Genre,
        Self::Composer,
        Self::Comment,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Title => "Title",
            Self::Artist => "Artist",
            Self::Album => "Album",
            Self::AlbumArtist => "Album artist",
            Self::Track => "Track number",
            Self::Disc => "Disc number",
            Self::Date => "Year / date",
            Self::Genre => "Genre",
            Self::Composer => "Composer",
            Self::Comment => "Comment",
        }
    }

    pub fn get(self, values: &TagValues) -> &str {
        match self {
            Self::Title => &values.title,
            Self::Artist => &values.artist,
            Self::Album => &values.album,
            Self::AlbumArtist => &values.album_artist,
            Self::Track => &values.track,
            Self::Disc => &values.disc,
            Self::Date => &values.date,
            Self::Genre => &values.genre,
            Self::Composer => &values.composer,
            Self::Comment => &values.comment,
        }
    }

    pub fn get_mut(self, values: &mut TagValues) -> &mut String {
        match self {
            Self::Title => &mut values.title,
            Self::Artist => &mut values.artist,
            Self::Album => &mut values.album,
            Self::AlbumArtist => &mut values.album_artist,
            Self::Track => &mut values.track,
            Self::Disc => &mut values.disc,
            Self::Date => &mut values.date,
            Self::Genre => &mut values.genre,
            Self::Composer => &mut values.composer,
            Self::Comment => &mut values.comment,
        }
    }

    pub fn is_numeric(self) -> bool {
        matches!(self, Self::Track | Self::Disc | Self::Date)
    }
}

#[derive(Clone, Debug)]
pub struct Cover {
    pub data: Vec<u8>,
    pub width: u32,
    pub height: u32,
    pub mime: String,
    pub picture_type: PictureType,
}

#[derive(Clone, Debug, Default)]
pub struct Metadata {
    pub values: TagValues,
    pub cover: Option<Arc<Cover>>,
}

impl Metadata {
    pub fn is_empty(&self) -> bool {
        self.values == TagValues::default() && self.cover.is_none()
    }
}

fn read_tagged(path: &Path) -> Result<TaggedFile> {
    Probe::open(path)?
        .guess_file_type()?
        .read()
        .with_context(|| format!("reading tags from {}", path.display()))
}

fn image_dimensions(data: &[u8]) -> Option<(u32, u32)> {
    let reader = image::ImageReader::new(std::io::Cursor::new(data))
        .with_guessed_format()
        .ok()?;
    reader.into_dimensions().ok()
}

fn read_cover(tag: &Tag) -> Option<Arc<Cover>> {
    let picture = tag
        .pictures()
        .iter()
        .find(|picture| picture.pic_type() == PictureType::CoverFront)
        .or_else(|| tag.pictures().first())?;
    let data = picture.data().to_vec();
    let (width, height) = image_dimensions(&data).unwrap_or((0, 0));
    let mime = picture
        .mime_type()
        .map(|mime| mime.as_str().to_string())
        .unwrap_or_else(|| image_mime(&data));
    Some(Arc::new(Cover {
        data,
        width,
        height,
        mime,
        picture_type: picture.pic_type(),
    }))
}

pub fn validate_tag_values(values: &TagValues) -> Result<()> {
    for (name, value) in [("track", &values.track), ("disc", &values.disc)] {
        let value = value.trim();
        if !value.is_empty() && value.parse::<u32>().is_err() {
            bail!("invalid {name} number: {value}");
        }
    }
    let date = values.date.trim();
    if !date.is_empty() && date.parse::<Timestamp>().is_err() {
        bail!("invalid date/year: {date}");
    }
    Ok(())
}

pub fn read_metadata(path: &Path) -> Result<Option<Metadata>> {
    let tagged = read_tagged(path)?;
    let Some(tag) = tagged.primary_tag().or_else(|| tagged.first_tag()) else {
        return Ok(Some(Metadata::default()));
    };
    let values = TagValues {
        title: tag
            .title()
            .map(|value| value.into_owned())
            .unwrap_or_default(),
        artist: tag
            .artist()
            .map(|value| value.into_owned())
            .unwrap_or_default(),
        album: tag
            .album()
            .map(|value| value.into_owned())
            .unwrap_or_default(),
        album_artist: tag
            .get_string(ItemKey::AlbumArtist)
            .unwrap_or_default()
            .to_string(),
        track: tag
            .track()
            .map(|value| value.to_string())
            .unwrap_or_default(),
        disc: tag
            .disk()
            .map(|value| value.to_string())
            .unwrap_or_default(),
        date: tag
            .date()
            .map(|value| value.to_string())
            .unwrap_or_default(),
        genre: tag
            .genre()
            .map(|value| value.into_owned())
            .unwrap_or_default(),
        composer: tag
            .get_string(ItemKey::Composer)
            .unwrap_or_default()
            .to_string(),
        comment: tag
            .comment()
            .map(|value| value.into_owned())
            .unwrap_or_default(),
    };
    Ok(Some(Metadata {
        values,
        cover: read_cover(tag),
    }))
}

pub fn write_metadata(path: &Path, metadata: &Metadata) -> Result<()> {
    validate_tag_values(&metadata.values)?;
    let mut tagged = read_tagged(path)?;
    let tag_type = tagged.primary_tag_type();
    if tagged.primary_tag_mut().is_none() {
        tagged.insert_tag(Tag::new(tag_type));
    }
    let tag = tagged
        .primary_tag_mut()
        .ok_or_else(|| anyhow::anyhow!("could not create a tag for this file"))?;

    if metadata.values.title.is_empty() {
        tag.remove_title();
    } else {
        tag.set_title(metadata.values.title.clone());
    }
    if metadata.values.artist.is_empty() {
        tag.remove_artist();
    } else {
        tag.set_artist(metadata.values.artist.clone());
    }
    if metadata.values.album.is_empty() {
        tag.remove_album();
    } else {
        tag.set_album(metadata.values.album.clone());
    }
    if metadata.values.album_artist.is_empty() {
        tag.remove_key(ItemKey::AlbumArtist);
    } else {
        tag.insert_text(ItemKey::AlbumArtist, metadata.values.album_artist.clone());
    }
    if metadata.values.composer.is_empty() {
        tag.remove_key(ItemKey::Composer);
    } else {
        tag.insert_text(ItemKey::Composer, metadata.values.composer.clone());
    }
    if metadata.values.genre.is_empty() {
        tag.remove_genre();
    } else {
        tag.set_genre(metadata.values.genre.clone());
    }
    if metadata.values.comment.is_empty() {
        tag.remove_comment();
    } else {
        tag.set_comment(metadata.values.comment.clone());
    }
    if metadata.values.track.trim().is_empty() {
        tag.remove_track();
    } else {
        let value = metadata
            .values
            .track
            .trim()
            .parse::<u32>()
            .with_context(|| format!("invalid track number: {}", metadata.values.track))?;
        tag.set_track(value);
    }
    if metadata.values.disc.trim().is_empty() {
        tag.remove_disk();
    } else {
        let value = metadata
            .values
            .disc
            .trim()
            .parse::<u32>()
            .with_context(|| format!("invalid disc number: {}", metadata.values.disc))?;
        tag.set_disk(value);
    }
    if metadata.values.date.trim().is_empty() {
        tag.remove_date();
    } else {
        let value = metadata
            .values
            .date
            .trim()
            .parse::<Timestamp>()
            .with_context(|| format!("invalid date/year: {}", metadata.values.date))?;
        tag.set_date(value);
    }

    while !tag.pictures().is_empty() {
        tag.remove_picture(0);
    }
    if let Some(cover) = &metadata.cover {
        let picture = Picture::unchecked(cover.data.clone())
            .pic_type(PictureType::CoverFront)
            .mime_type(MimeType::from_str(&cover.mime))
            .build();
        tag.push_picture(picture);
    }

    tagged.save_to_path(path, WriteOptions::default())?;
    Ok(())
}

pub fn image_mime(data: &[u8]) -> String {
    match image::guess_format(data) {
        Ok(image::ImageFormat::Jpeg) => "image/jpeg",
        Ok(image::ImageFormat::Png) => "image/png",
        Ok(image::ImageFormat::Gif) => "image/gif",
        Ok(image::ImageFormat::Bmp) => "image/bmp",
        Ok(image::ImageFormat::Tiff) => "image/tiff",
        Ok(image::ImageFormat::WebP) => "image/webp",
        _ => "application/octet-stream",
    }
    .to_string()
}

pub fn make_cover(data: Vec<u8>) -> Result<Cover> {
    let (width, height) = image_dimensions(&data)
        .ok_or_else(|| anyhow::anyhow!("unsupported or invalid image data"))?;
    let mime = image_mime(&data);
    Ok(Cover {
        data,
        width,
        height,
        mime,
        picture_type: PictureType::CoverFront,
    })
}

pub fn cover_equal(left: &Option<Arc<Cover>>, right: &Option<Arc<Cover>>) -> bool {
    match (left, right) {
        (None, None) => true,
        (Some(left), Some(right)) => left.data == right.data,
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_bad_metadata_values() {
        let mut metadata = Metadata::default();
        metadata.values.track = "x".into();
        assert!(metadata.values.track.parse::<u32>().is_err());
        metadata.values.date = "not a date".into();
        assert!(metadata.values.date.parse::<Timestamp>().is_err());
    }

    #[test]
    fn generated_cover_has_dimensions() {
        let image = image::RgbaImage::from_pixel(4, 4, image::Rgba([1, 2, 3, 255]));
        let mut bytes = Vec::new();
        image::DynamicImage::ImageRgba8(image)
            .write_to(
                &mut std::io::Cursor::new(&mut bytes),
                image::ImageFormat::Png,
            )
            .unwrap();
        let cover = make_cover(bytes).unwrap();
        assert_eq!(cover.width, 4);
        assert_eq!(cover.height, 4);
        assert_eq!(cover.mime, "image/png");
    }
}
