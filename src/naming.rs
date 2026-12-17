use anyhow::{Result, bail};

use crate::metadata::{Field, TagValues};

pub const DEFAULT_PATTERN: &str = "{track:02}. {artist} - {title}";
pub const TRACK_TITLE_PATTERN: &str = "{track:02}. {title}";

#[derive(Clone, Debug)]
enum Part {
    Literal(String),
    Field { field: Field, width: Option<usize> },
    Filename,
}

fn field_from_name(name: &str) -> Option<Field> {
    match name.to_ascii_lowercase().as_str() {
        "title" => Some(Field::Title),
        "artist" => Some(Field::Artist),
        "album" => Some(Field::Album),
        "albumartist" | "album_artist" | "album-artist" => Some(Field::AlbumArtist),
        "track" => Some(Field::Track),
        "disc" => Some(Field::Disc),
        "date" | "year" => Some(Field::Date),
        "genre" => Some(Field::Genre),
        "composer" => Some(Field::Composer),
        "comment" => Some(Field::Comment),
        _ => None,
    }
}

fn parse_pattern(pattern: &str) -> Result<Vec<Part>> {
    let mut parts = Vec::new();
    let mut rest = pattern;
    while let Some(open) = rest.find('{') {
        if open > 0 {
            parts.push(Part::Literal(rest[..open].to_string()));
        }
        let after_open = &rest[open + 1..];
        let Some(close) = after_open.find('}') else {
            bail!("unclosed token in filename pattern");
        };
        let token = &after_open[..close];
        let (name, width) = match token.split_once(':') {
            Some((name, width)) => {
                let width = width
                    .parse::<usize>()
                    .map_err(|_| anyhow::anyhow!("invalid width in {{{token}}}"))?;
                (name, Some(width))
            }
            None => (token, None),
        };
        let name = name.trim();
        if name.eq_ignore_ascii_case("filename") {
            parts.push(Part::Filename);
        } else {
            let field = field_from_name(name)
                .ok_or_else(|| anyhow::anyhow!("unknown filename token: {{{token}}}"))?;
            parts.push(Part::Field { field, width });
        }
        rest = &after_open[close + 1..];
    }
    if !rest.is_empty() {
        parts.push(Part::Literal(rest.to_string()));
    }
    if parts.is_empty() {
        bail!("filename pattern is empty");
    }
    Ok(parts)
}

pub fn render(pattern: &str, values: &TagValues, filename: &str) -> Result<String> {
    let parts = parse_pattern(pattern)?;
    let mut result = String::new();
    for part in parts {
        match part {
            Part::Literal(text) => result.push_str(&text),
            Part::Filename => result.push_str(filename),
            Part::Field { field, width } => {
                let value = field.get(values).trim();
                if let Some(width) = width {
                    if let Ok(number) = value.parse::<u32>() {
                        result.push_str(&format!("{number:0width$}"));
                        continue;
                    }
                }
                result.push_str(value);
            }
        }
    }
    Ok(result)
}

pub fn validate(pattern: &str) -> Result<()> {
    parse_pattern(pattern).map(|_| ())
}

pub fn sanitize_component(input: &str) -> String {
    let mut output = String::new();
    for character in input.chars() {
        match character {
            '/' | '\\' | '\0' => output.push('_'),
            character if character.is_control() => output.push('_'),
            character => output.push(character),
        }
    }
    let output = output
        .trim_start_matches(|character: char| character == ' ' || character == '.')
        .trim_end_matches(|character: char| character == ' ' || character == '.')
        .to_string();
    if output.is_empty() {
        "Untitled".into()
    } else {
        output
    }
}

pub fn help_text() -> &'static str {
    "Tokens: {filename} {title} {artist} {album} {albumartist} {track} {disc} {date} {genre} {composer} {comment}. Use {track:02} for zero-padding."
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn renders_tags_and_filename() {
        let values = TagValues {
            title: "Song".into(),
            artist: "Artist".into(),
            track: "3".into(),
            ..TagValues::default()
        };
        assert_eq!(
            render("{track:02} {artist} - {title}", &values, "ignored").unwrap(),
            "03 Artist - Song"
        );
        assert_eq!(
            render(DEFAULT_PATTERN, &values, "ignored").unwrap(),
            "03. Artist - Song"
        );
        assert_eq!(
            render(TRACK_TITLE_PATTERN, &values, "ignored").unwrap(),
            "03. Song"
        );
        assert_eq!(
            render("{filename}", &values, "original").unwrap(),
            "original"
        );
    }

    #[test]
    fn rejects_unknown_tokens() {
        assert!(validate("{bogus}").is_err());
        assert!(validate("{title").is_err());
        assert!(validate("").is_err());
    }

    #[test]
    fn sanitizes_path_separators() {
        assert_eq!(sanitize_component("AC/DC: Live?"), "AC_DC: Live?");
        assert_eq!(
            sanitize_component(". Sirius OS - Track"),
            "Sirius OS - Track"
        );
        assert_eq!(sanitize_component("...Song..."), "Song");
        assert_eq!(sanitize_component("   "), "Untitled");
    }
}
