#[derive(Debug, Clone, Default)]
pub(super) struct ContainerInfo {
    pub video_codec: Option<String>,
    pub audio_codec: Option<String>,
    pub average_bitrate_bps: Option<u64>,
    pub maximum_bitrate_bps: Option<u64>,
}

#[derive(Debug, Clone, Default)]
pub(super) struct ManifestInfo {
    pub variants: Vec<VariantDeclaration>,
}

#[derive(Debug, Clone)]
pub(super) struct VariantDeclaration {
    pub width: Option<u32>,
    pub height: Option<u32>,
    pub video_codec: Option<String>,
    pub audio_codec: Option<String>,
    pub bandwidth_bps: Option<u64>,
    pub average_bandwidth_bps: Option<u64>,
    pub bitrate_source: &'static str,
}

impl VariantDeclaration {
    pub(super) fn declared_bitrate_bps(&self) -> Option<u64> {
        self.bandwidth_bps
            .or(self.average_bandwidth_bps)
            .filter(|value| *value > 0)
    }
}

#[derive(Debug, Clone, Default)]
pub(super) struct RequestEvidence {
    pub container: Option<ContainerInfo>,
    pub manifest: Option<ManifestInfo>,
}

pub(super) enum VariantMatch<'a> {
    Selected(&'a VariantDeclaration),
    Ambiguous,
    Unmatched,
}

struct Mp4Box {
    kind: [u8; 4],
    body: usize,
    end: usize,
}

struct SampleEntryInfo {
    codec: String,
    average_bitrate_bps: u32,
    maximum_bitrate_bps: u32,
}

fn be_u16(data: &[u8], offset: usize) -> Option<u16> {
    Some(u16::from_be_bytes(
        data.get(offset..offset + 2)?.try_into().ok()?,
    ))
}

fn be_u32(data: &[u8], offset: usize) -> Option<u32> {
    Some(u32::from_be_bytes(
        data.get(offset..offset + 4)?.try_into().ok()?,
    ))
}

fn be_u64(data: &[u8], offset: usize) -> Option<u64> {
    Some(u64::from_be_bytes(
        data.get(offset..offset + 8)?.try_into().ok()?,
    ))
}

fn fourcc(data: &[u8], offset: usize) -> Option<[u8; 4]> {
    data.get(offset..offset + 4)?.try_into().ok()
}

fn box_at(data: &[u8], offset: usize, limit: usize) -> Option<Mp4Box> {
    if offset.checked_add(8)? > limit {
        return None;
    }
    let size32 = be_u32(data, offset)?;
    let kind = fourcc(data, offset + 4)?;
    let (header, size) = match size32 {
        0 => (8usize, limit - offset),
        1 => {
            let size64 = be_u64(data, offset + 8)?;
            (16usize, usize::try_from(size64).ok()?)
        }
        value => (8usize, value as usize),
    };
    if size < header {
        return None;
    }
    let end = offset.checked_add(size)?;
    if end > limit {
        return None;
    }
    Some(Mp4Box {
        kind,
        body: offset + header,
        end,
    })
}

fn boxes(data: &[u8], start: usize, end: usize) -> Vec<Mp4Box> {
    let mut result = Vec::new();
    let mut offset = start;
    while offset.checked_add(8).is_some_and(|value| value <= end) && result.len() < 4096 {
        let Some(parsed) = box_at(data, offset, end) else {
            break;
        };
        let next = parsed.end;
        result.push(parsed);
        if next <= offset {
            break;
        }
        offset = next;
    }
    result
}

fn ascii_fourcc(value: [u8; 4]) -> Option<String> {
    if value.iter().all(|byte| byte.is_ascii_graphic()) {
        Some(
            value
                .iter()
                .map(|byte| (*byte as char).to_ascii_lowercase())
                .collect(),
        )
    } else {
        None
    }
}

fn find_moov(data: &[u8]) -> Option<(usize, usize)> {
    if let Some(parsed) = boxes(data, 0, data.len())
        .into_iter()
        .find(|current| &current.kind == b"moov")
    {
        return Some((parsed.body, parsed.end));
    }
    let mut offset = 0usize;
    while offset
        .checked_add(8)
        .is_some_and(|value| value <= data.len())
    {
        if &data[offset + 4..offset + 8] == b"moov" {
            if let Some(size) = be_u32(data, offset) {
                let size = size as usize;
                let end = offset.checked_add(size);
                if size >= 8 && end.is_some_and(|value| value <= data.len()) {
                    return Some((offset + 8, end.unwrap_or(offset)));
                }
            }
        }
        offset += 1;
    }
    None
}

pub(super) fn parse_mp4(data: &[u8]) -> Option<ContainerInfo> {
    let (moov_body, moov_end) = find_moov(data)?;
    let mut info = ContainerInfo::default();
    for entry in boxes(data, moov_body, moov_end) {
        if &entry.kind == b"trak" {
            parse_track(data, entry.body, entry.end, &mut info);
        }
    }
    let observed = info.video_codec.is_some()
        || info.audio_codec.is_some()
        || info.average_bitrate_bps.is_some()
        || info.maximum_bitrate_bps.is_some();
    observed.then_some(info)
}

fn parse_track(data: &[u8], start: usize, end: usize, info: &mut ContainerInfo) {
    let mut handler: Option<[u8; 4]> = None;
    let mut sample_table: Option<(usize, usize)> = None;
    for entry in boxes(data, start, end) {
        if &entry.kind != b"mdia" {
            continue;
        }
        for media in boxes(data, entry.body, entry.end) {
            if &media.kind == b"hdlr" {
                if let Some(kind) = fourcc(data, media.body + 8) {
                    handler = Some(kind);
                }
            } else if &media.kind == b"minf" {
                for media_info in boxes(data, media.body, media.end) {
                    if &media_info.kind != b"stbl" {
                        continue;
                    }
                    for table in boxes(data, media_info.body, media_info.end) {
                        if &table.kind == b"stsd" {
                            sample_table = Some((table.body, table.end));
                        }
                    }
                }
            }
        }
    }
    let Some(handler) = handler else {
        return;
    };
    let Some((table_body, table_end)) = sample_table else {
        return;
    };
    if &handler == b"vide" {
        if let Some(entry) = parse_sample_entry(data, table_body, table_end, true) {
            if info.video_codec.is_none() {
                info.video_codec = Some(entry.codec);
            }
            if info.average_bitrate_bps.is_none() && entry.average_bitrate_bps > 0 {
                info.average_bitrate_bps = Some(u64::from(entry.average_bitrate_bps));
            }
            if info.maximum_bitrate_bps.is_none() && entry.maximum_bitrate_bps > 0 {
                info.maximum_bitrate_bps = Some(u64::from(entry.maximum_bitrate_bps));
            }
        }
    } else if &handler == b"soun" {
        if let Some(entry) = parse_sample_entry(data, table_body, table_end, false) {
            if info.audio_codec.is_none() {
                info.audio_codec = Some(entry.codec);
            }
        }
    }
}

fn parse_sample_entry(
    data: &[u8],
    table_body: usize,
    table_end: usize,
    visual: bool,
) -> Option<SampleEntryInfo> {
    let entry = boxes(data, table_body.checked_add(8)?, table_end)
        .into_iter()
        .next()?;
    let format = ascii_fourcc(entry.kind)?;
    let mut info = SampleEntryInfo {
        codec: format.clone(),
        average_bitrate_bps: 0,
        maximum_bitrate_bps: 0,
    };
    let child_start = if visual {
        entry.body.checked_add(78)?
    } else {
        let version = be_u16(data, entry.body.checked_add(8)?).unwrap_or(0);
        entry.body.checked_add(if version >= 1 { 44 } else { 28 })?
    };
    if child_start < entry.end {
        for child in boxes(data, child_start, entry.end) {
            match &child.kind {
                b"btrt" => {
                    if let (Some(maximum), Some(average)) = (
                        be_u32(data, child.body.checked_add(4)?),
                        be_u32(data, child.body.checked_add(8)?),
                    ) {
                        info.maximum_bitrate_bps = maximum;
                        info.average_bitrate_bps = average;
                    }
                }
                b"avcC" => {
                    if visual && child.body.checked_add(4)? <= child.end {
                        if format == "avc1" || format == "avc3" {
                            let profile = data[child.body + 1];
                            let compatibility = data[child.body + 2];
                            let level = data[child.body + 3];
                            info.codec =
                                format!("{format}.{profile:02X}{compatibility:02X}{level:02X}");
                        }
                    }
                }
                b"esds" => {
                    if !visual {
                        if let Some(codec) = parse_esds_codec(data, child.body, child.end) {
                            info.codec = codec;
                        }
                    }
                }
                _ => {}
            }
        }
    }
    Some(info)
}

fn descriptor_length(data: &[u8], offset: usize) -> Option<(usize, usize)> {
    let mut length = 0usize;
    let mut position = offset;
    for _ in 0..4 {
        let byte = *data.get(position)?;
        position += 1;
        length = (length << 7) | usize::from(byte & 0x7F);
        if byte & 0x80 == 0 {
            return Some((length, position));
        }
    }
    None
}

fn parse_esds_codec(data: &[u8], start: usize, end: usize) -> Option<String> {
    let mut position = start.checked_add(4)?;
    let mut guard = 0usize;
    while position < end && guard < 16 {
        guard += 1;
        let tag = *data.get(position)?;
        position += 1;
        let (length, next) = descriptor_length(data, position)?;
        position = next;
        if tag == 0x03 {
            position = position.checked_add(3)?;
            continue;
        }
        if tag == 0x04 {
            let object_type = *data.get(position)?;
            let mut nested = position.checked_add(13)?;
            let mut nested_guard = 0usize;
            while nested < end && nested_guard < 8 {
                nested_guard += 1;
                let nested_tag = *data.get(nested)?;
                nested += 1;
                let (nested_length, nested_next) = descriptor_length(data, nested)?;
                nested = nested_next;
                if nested_tag == 0x05 {
                    let first = *data.get(nested)?;
                    let mut audio_object_type = u32::from(first >> 3);
                    if audio_object_type == 31 {
                        let second = *data.get(nested + 1)?;
                        audio_object_type =
                            32 + (u32::from(first & 0x07) << 3) + u32::from(second >> 3);
                    }
                    return Some(format!("mp4a.{object_type:02X}.{audio_object_type}"));
                }
                nested = nested.checked_add(nested_length)?;
            }
            return None;
        }
        position = position.checked_add(length)?;
    }
    None
}

pub(super) fn content_type_codecs(value: &str) -> Option<String> {
    let lower = value.to_ascii_lowercase();
    let index = lower.find("codecs=")?;
    let rest = value[index + 7..].trim_start();
    let extracted = if let Some(stripped) = rest.strip_prefix('"') {
        stripped.split('"').next().unwrap_or_default()
    } else if let Some(stripped) = rest.strip_prefix('\'') {
        stripped.split('\'').next().unwrap_or_default()
    } else {
        rest.split(';').next().unwrap_or_default().trim()
    };
    let trimmed = extracted.trim();
    (!trimmed.is_empty()).then(|| trimmed.to_string())
}

pub(super) fn split_codecs(list: &str) -> (Option<String>, Option<String>) {
    let mut video = None;
    let mut audio = None;
    for raw in list.split(',') {
        let codec = raw.trim();
        if codec.is_empty() {
            continue;
        }
        let lower = codec.to_ascii_lowercase();
        let is_video = [
            "avc1", "avc3", "hvc1", "hev1", "vp08", "vp09", "av01", "dvh1", "dvhe",
        ]
        .iter()
        .any(|prefix| lower.starts_with(prefix));
        let is_audio = ["mp4a", "ac-3", "ec-3", "opus", "flac", "mp3"]
            .iter()
            .any(|prefix| lower.starts_with(prefix));
        if is_video && video.is_none() {
            video = Some(codec.to_string());
        } else if is_audio && audio.is_none() {
            audio = Some(codec.to_string());
        }
    }
    (video, audio)
}

fn attribute_list(input: &str) -> Vec<(String, String)> {
    let bytes = input.as_bytes();
    let mut attrs = Vec::new();
    let mut index = 0usize;
    while index < bytes.len() {
        while index < bytes.len() && !bytes[index].is_ascii_alphabetic() {
            index += 1;
        }
        let name_start = index;
        while index < bytes.len()
            && (bytes[index].is_ascii_alphanumeric()
                || matches!(bytes[index], b'_' | b'-' | b':' | b'.'))
        {
            index += 1;
        }
        let name = &input[name_start..index];
        while index < bytes.len() && bytes[index].is_ascii_whitespace() {
            index += 1;
        }
        if index >= bytes.len() || bytes[index] != b'=' {
            if index == name_start && index < bytes.len() {
                index += 1;
            }
            continue;
        }
        index += 1;
        while index < bytes.len() && bytes[index].is_ascii_whitespace() {
            index += 1;
        }
        let value = if index < bytes.len() && (bytes[index] == b'"' || bytes[index] == b'\'') {
            let quote = bytes[index];
            index += 1;
            let value_start = index;
            while index < bytes.len() && bytes[index] != quote {
                index += 1;
            }
            let value = input[value_start..index].to_string();
            if index < bytes.len() {
                index += 1;
            }
            value
        } else {
            let value_start = index;
            while index < bytes.len()
                && !bytes[index].is_ascii_whitespace()
                && !matches!(bytes[index], b',' | b'>' | b'/')
            {
                index += 1;
            }
            input[value_start..index].to_string()
        };
        if !name.is_empty() {
            attrs.push((name.to_ascii_uppercase(), value));
        }
    }
    attrs
}

fn attr<'a>(attrs: &'a [(String, String)], name: &str) -> Option<&'a str> {
    attrs
        .iter()
        .find(|(key, _)| key == name)
        .map(|(_, value)| value.as_str())
}

fn parse_resolution(value: &str) -> Option<(u32, u32)> {
    let (width, height) = value.split_once(['x', 'X'])?;
    Some((width.trim().parse().ok()?, height.trim().parse().ok()?))
}

fn hls_variants(text: &str) -> Vec<VariantDeclaration> {
    let mut variants = Vec::new();
    for line in text.lines() {
        let trimmed = line.trim();
        let Some(rest) = trimmed.strip_prefix("#EXT-X-STREAM-INF:") else {
            continue;
        };
        let attrs = attribute_list(rest);
        let bandwidth_bps = attr(&attrs, "BANDWIDTH").and_then(|value| value.trim().parse().ok());
        let average_bandwidth_bps =
            attr(&attrs, "AVERAGE-BANDWIDTH").and_then(|value| value.trim().parse().ok());
        let (video_codec, audio_codec) = attr(&attrs, "CODECS")
            .map(split_codecs)
            .unwrap_or((None, None));
        let (width, height) = attr(&attrs, "RESOLUTION")
            .and_then(parse_resolution)
            .map(|(width, height)| (Some(width), Some(height)))
            .unwrap_or((None, None));
        if bandwidth_bps.is_none()
            && average_bandwidth_bps.is_none()
            && video_codec.is_none()
            && width.is_none()
        {
            continue;
        }
        let bitrate_source = if bandwidth_bps.is_some() {
            "manifest_hls_bandwidth"
        } else {
            "manifest_hls_average_bandwidth"
        };
        variants.push(VariantDeclaration {
            width,
            height,
            video_codec,
            audio_codec,
            bandwidth_bps,
            average_bandwidth_bps,
            bitrate_source,
        });
    }
    variants
}

fn dash_variants(text: &str) -> Vec<VariantDeclaration> {
    let mut variants = Vec::new();
    let mut adaptation: Vec<(String, String)> = Vec::new();
    for chunk in text.split('<') {
        let Some(end) = chunk.find('>') else {
            continue;
        };
        let tag = chunk[..end].trim();
        if tag.starts_with("AdaptationSet") {
            adaptation = attribute_list(tag);
        } else if tag.starts_with("/AdaptationSet") {
            adaptation.clear();
        } else if tag.starts_with("Representation") {
            let attrs = attribute_list(tag);
            let merged = |name: &str| {
                attr(&attrs, name)
                    .or_else(|| attr(&adaptation, name))
                    .map(str::to_string)
            };
            let bandwidth_bps = merged("BANDWIDTH").and_then(|value| value.trim().parse().ok());
            let mime = merged("MIMETYPE").unwrap_or_default();
            let (video_codec, audio_codec) = merged("CODECS")
                .map(|value| split_codecs(&value))
                .unwrap_or((None, None));
            let width = merged("WIDTH").and_then(|value| value.trim().parse().ok());
            let height = merged("HEIGHT").and_then(|value| value.trim().parse().ok());
            let video_representation =
                mime.starts_with("video/") || video_codec.is_some() || mime.is_empty();
            if !video_representation {
                continue;
            }
            if bandwidth_bps.is_none() && video_codec.is_none() && width.is_none() {
                continue;
            }
            variants.push(VariantDeclaration {
                width,
                height,
                video_codec,
                audio_codec,
                bandwidth_bps,
                average_bandwidth_bps: None,
                bitrate_source: "manifest_dash_bandwidth",
            });
        }
    }
    variants
}

pub(super) fn parse_manifest(url: &str, text: &str) -> Option<ManifestInfo> {
    let variants = if text.contains("#EXTM3U") {
        hls_variants(text)
    } else if text.contains("<MPD") || text.contains("<mpd") {
        dash_variants(text)
    } else if url.to_ascii_lowercase().contains(".mpd") {
        dash_variants(text)
    } else {
        Vec::new()
    };
    (!variants.is_empty()).then_some(ManifestInfo { variants })
}

pub(super) fn select_variant<'a>(
    info: &'a ManifestInfo,
    width: Option<u32>,
    height: Option<u32>,
    video_codec: Option<&str>,
) -> VariantMatch<'a> {
    if info.variants.is_empty() {
        return VariantMatch::Unmatched;
    }
    if info.variants.len() == 1 {
        return VariantMatch::Selected(&info.variants[0]);
    }
    let mut candidates: Vec<&VariantDeclaration> = info.variants.iter().collect();
    if let (Some(width), Some(height)) = (width, height) {
        let with_dimensions: Vec<&VariantDeclaration> = candidates
            .iter()
            .copied()
            .filter(|variant| variant.width.is_some() || variant.height.is_some())
            .collect();
        if !with_dimensions.is_empty() {
            candidates = with_dimensions
                .into_iter()
                .filter(|variant| variant.width == Some(width) && variant.height == Some(height))
                .collect();
        }
    }
    if let Some(codec) = video_codec {
        let declared: Vec<&VariantDeclaration> = candidates
            .iter()
            .copied()
            .filter(|variant| variant.video_codec.is_some())
            .collect();
        if !declared.is_empty() {
            let normalized = codec.to_ascii_lowercase();
            candidates = declared
                .into_iter()
                .filter(|variant| {
                    variant
                        .video_codec
                        .as_deref()
                        .is_some_and(|value| value.eq_ignore_ascii_case(&normalized))
                })
                .collect();
        }
    }
    match candidates.len() {
        0 => VariantMatch::Unmatched,
        1 => VariantMatch::Selected(candidates[0]),
        _ => {
            let first = candidates[0].declared_bitrate_bps();
            let uniform = first.is_some()
                && candidates
                    .iter()
                    .all(|variant| variant.declared_bitrate_bps() == first);
            if uniform {
                VariantMatch::Selected(candidates[0])
            } else {
                VariantMatch::Ambiguous
            }
        }
    }
}
