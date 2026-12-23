// Licensed under the Apache License, Version 2.0

//! `multipart/form-data` bodies, as the npm `form-data` package (4.x) writes them.

use rand::Rng;

use crate::runtime::model::Variant;

const LINE_BREAK: &str = "\r\n";

/// The body and its `content-type` for `msg.payload` (`typeof payload === "object"`).
pub(crate) fn build(payload: &Variant) -> Result<(Vec<u8>, String), String> {
    let mut rng = rand::rng();
    let boundary: String = std::iter::repeat_with(|| char::from(b'0' + rng.random_range(0..10u8))).take(24).collect();
    let boundary = format!("--------------------------{boundary}");
    let mut body = Vec::new();
    let fields: Vec<(String, &Variant)> = match payload {
        Variant::Object(map) => map.iter().map(|(k, v)| (k.clone(), v)).collect(),
        Variant::Array(items) => items.iter().enumerate().map(|(i, v)| (i.to_string(), v)).collect(),
        _ => Vec::new(),
    };
    for (name, value) in fields {
        let (data, options): (Variant, Option<&Variant>) = match value {
            Variant::Null => continue,
            Variant::String(_) | Variant::Bytes(_) => (value.clone(), None),
            Variant::Object(map) if map.contains_key("value") => (map["value"].clone(), map.get("options")),
            other => (Variant::String(serde_json::to_string(other).map_err(|e| e.to_string())?), None),
        };
        append(&mut body, &boundary, &name, &data, options)?;
    }
    body.extend_from_slice(format!("--{boundary}--{LINE_BREAK}").as_bytes());
    Ok((body, format!("multipart/form-data; boundary={boundary}")))
}

fn append(
    body: &mut Vec<u8>,
    boundary: &str,
    field: &str,
    value: &Variant,
    options: Option<&Variant>,
) -> Result<(), String> {
    let option = |key: &str| match options {
        Some(Variant::Object(map)) => map.get(key).and_then(Variant::as_str).map(str::to_owned),
        _ => None,
    };
    let data: Vec<u8> = match value {
        Variant::String(s) => s.clone().into_bytes(),
        Variant::Bytes(b) => b.clone(),
        Variant::Number(n) => super::js::number_string(n).into_bytes(),
        Variant::Array(_) => return Err("Arrays are not supported.".to_owned()),
        other => super::js::string(other).into_bytes(),
    };
    // `_getContentDisposition`: `filepath` as given, else the base name of `filename`.
    let filename = option("filepath")
        .map(|p| p.replace('\\', "/"))
        .or_else(|| option("filename").map(|f| f.rsplit(['/', '\\']).next().unwrap_or_default().to_owned()));
    let mut disposition = format!("form-data; name=\"{field}\"");
    if let Some(filename) = filename.as_deref().filter(|f| !f.is_empty()) {
        disposition.push_str(&format!("; filename=\"{filename}\""));
    }
    // `_getContentType`: the option, else the type of the file name, else a Buffer is binary.
    let content_type = option("contentType")
        .or_else(|| {
            let name = option("filepath").or_else(|| option("filename"))?;
            mime_guess::from_path(name).first_raw().map(str::to_owned)
        })
        .or_else(|| matches!(value, Variant::Bytes(_)).then(|| "application/octet-stream".to_owned()));
    let mut head = format!("--{boundary}{LINE_BREAK}Content-Disposition: {disposition}{LINE_BREAK}");
    if let Some(content_type) = content_type {
        head.push_str(&format!("Content-Type: {content_type}{LINE_BREAK}"));
    }
    head.push_str(LINE_BREAK);
    body.extend_from_slice(head.as_bytes());
    body.extend_from_slice(&data);
    body.extend_from_slice(LINE_BREAK.as_bytes());
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parts_are_the_ones_of_form_data() {
        let mut file = crate::runtime::model::VariantObjectMap::new();
        file.insert("value".to_owned(), Variant::Bytes(b"Hello World".to_vec()));
        let mut options = crate::runtime::model::VariantObjectMap::new();
        options.insert("filename".to_owned(), Variant::String("file.txt".to_owned()));
        file.insert("options".to_owned(), Variant::Object(options));
        let mut payload = crate::runtime::model::VariantObjectMap::new();
        payload.insert("file".to_owned(), Variant::Object(file));
        payload.insert("other".to_owned(), Variant::Number(123.into()));
        let (body, content_type) = build(&Variant::Object(payload)).unwrap();
        let boundary = content_type.strip_prefix("multipart/form-data; boundary=").unwrap();
        assert_eq!(boundary.len(), 50);
        let expected = format!(
            "--{boundary}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"file.txt\"\r\nContent-Type: text/plain\r\n\r\nHello World\r\n--{boundary}\r\nContent-Disposition: form-data; name=\"other\"\r\n\r\n123\r\n--{boundary}--\r\n"
        );
        assert_eq!(String::from_utf8(body).unwrap(), expected);
    }
}
