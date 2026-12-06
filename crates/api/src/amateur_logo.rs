use crate::supabase::SupabaseRest;
use base64::{engine::general_purpose::STANDARD, Engine};
use serde::Deserialize;
use serde_json::json;

const BUCKET: &str = "amateur-logos";
const MAX_BYTES: usize = 256 * 1024;

#[derive(Clone, Debug, Deserialize)]
pub(crate) struct AmateurLogoRequest {
    init_data: Option<String>,
    kind: Option<String>,
    id: Option<String>,
    data: Option<String>,
}

#[derive(Clone, Debug, Deserialize)]
struct LogoOwner {
    owner_tg: i64,
}

fn valid_uuid(value: &str) -> bool {
    let value = value.as_bytes();
    if value.len() != 36 { return false; }
    for (index, byte) in value.iter().enumerate() {
        if [8, 13, 18, 23].contains(&index) {
            if *byte != b'-' { return false; }
        } else if !byte.is_ascii_hexdigit() {
            return false;
        }
    }
    true
}

fn sniff(bytes: &[u8]) -> Option<&'static str> {
    if bytes.len() >= 8
        && bytes[0..8] == [0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a]
    {
        return Some("image/png");
    }
    if bytes.len() >= 3 && bytes[0..3] == [0xff, 0xd8, 0xff] {
        return Some("image/jpeg");
    }
    if bytes.len() >= 12
        && &bytes[0..4] == b"RIFF"
        && &bytes[8..12] == b"WEBP"
    {
        return Some("image/webp");
    }
    None
}

fn decode_image_data(value: &str) -> Result<Vec<u8>, &'static str> {
    let encoded = value.split_once(',')
        .map(|(_, data)| data)
        .unwrap_or(value)
        .trim();
    if encoded.is_empty() {
        return Err("no_image");
    }
    if encoded.len() > MAX_BYTES.saturating_mul(14) / 10 {
        return Err("too_big");
    }
    let bytes = STANDARD.decode(encoded).map_err(|_| "bad_base64")?;
    if bytes.len() > MAX_BYTES {
        return Err("too_big");
    }
    Ok(bytes)
}

fn extension(mime: &str) -> &'static str {
    match mime {
        "image/png" => "png",
        "image/jpeg" => "jpg",
        _ => "webp",
    }
}

/// Upload only after both Telegram identity and database ownership have been
/// verified. The ownership preflight prevents a non-owner from overwriting the
/// public object before the SQL ownership RPC returns false.
pub(crate) async fn upload_amateur_logo(
    db: &SupabaseRest,
    request: AmateurLogoRequest,
) -> Result<(u16, serde_json::Value), String> {
    let init_data = request.init_data.as_deref().map(str::trim).unwrap_or("");
    if init_data.is_empty() {
        return Ok((401, json!({ "error": "no_signature" })));
    }
    let kind = request.kind.as_deref().unwrap_or("");
    if kind != "league" && kind != "team" {
        return Ok((400, json!({ "error": "bad_kind" })));
    }
    let id = request.id.as_deref().unwrap_or("").trim();
    if !valid_uuid(id) {
        return Ok((400, json!({ "error": "bad_id" })));
    }
    let data = request.data.as_deref().unwrap_or("");
    if data.is_empty() {
        return Ok((400, json!({ "error": "no_image" })));
    }

    let telegram_id: i64 = match db.rpc(
        "amateur_me",
        &json!({ "p_init_data": init_data }),
    ).await {
        Ok(value) if value > 0 => value,
        _ => return Ok((401, json!({ "error": "bad_signature" }))),
    };

    let table = if kind == "league" { "amateur_league" } else { "amateur_team" };
    let owners: Vec<LogoOwner> = db.select(
        table,
        &[
            ("select".into(), "owner_tg".into()),
            ("id".into(), format!("eq.{id}")),
            ("limit".into(), "1".into()),
        ],
    ).await?;
    if !owners.first().is_some_and(|owner| owner.owner_tg == telegram_id) {
        return Ok((403, json!({ "error": "not_owner" })));
    }

    let bytes = match decode_image_data(data) {
        Ok(bytes) => bytes,
        Err(error) if error == "too_big" => return Ok((413, json!({ "error": error }))),
        Err(error) => return Ok((400, json!({ "error": error }))),
    };
    let Some(mime) = sniff(&bytes) else {
        return Ok((415, json!({ "error": "not_an_image" })));
    };

    let object_path = format!("{kind}/{id}.{}", extension(mime));
    db.upload_storage_object(BUCKET, &object_path, mime, bytes).await
        .map_err(|error| format!("upload_failed: {error}"))?;

    let base_url = db.public_url()?;
    let public_url = format!(
        "{base_url}/storage/v1/object/public/{BUCKET}/{object_path}"
    );
    let saved: bool = db.rpc(
        "amateur_set_logo",
        &json!({
            "p_telegram_id": telegram_id,
            "p_kind": kind,
            "p_id": id,
            "p_url": public_url,
        }),
    ).await?;
    if !saved {
        return Ok((403, json!({ "error": "not_owner" })));
    }
    Ok((200, json!({ "url": public_url })))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn logo_signature_sniffer_accepts_only_png_jpeg_and_webp() {
        assert_eq!(sniff(&[0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a]), Some("image/png"));
        assert_eq!(sniff(&[0xff, 0xd8, 0xff]), Some("image/jpeg"));
        assert_eq!(sniff(b"RIFF1234WEBP"), Some("image/webp"));
        assert_eq!(sniff(b"<html>not an image</html>"), None);
    }

    #[test]
    fn object_ids_and_image_size_are_validated_before_storage() {
        assert!(valid_uuid("550e8400-e29b-41d4-a716-446655440000"));
        assert!(!valid_uuid("550e8400-e29b-41d4-a716-446655440000/path"));
        assert!(decode_image_data("%%%").is_err());
        assert_eq!(decode_image_data(""), Err("no_image"));
    }

    #[test]
    fn data_uri_prefix_is_removed_before_base64_decode() {
        let bytes = decode_image_data("data:image/png;base64,aGVsbG8=").unwrap();
        assert_eq!(bytes, b"hello");
        assert_eq!(extension("image/png"), "png");
        assert_eq!(extension("image/jpeg"), "jpg");
        assert_eq!(extension("image/webp"), "webp");
    }
}
