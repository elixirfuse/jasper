//! MIME type ↔ file extension mapping for attachment handling.
//!
//! Exports carry attachments with either a MIME type (enex resources,
//! API-returned assets) or an extension but no type. [`extension_for_mime`]
//! and [`mime_for_extension`] bridge both directions for the types that
//! actually appear in note imports.

/// Map a MIME type to the canonical file extension (no leading dot).
/// Returns `""` for unknown types.
pub fn extension_for_mime(mime: &str) -> &'static str {
    let base = mime
        .split(';')
        .next()
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase();
    match base.as_str() {
        "text/html" => "html",
        "text/plain" => "txt",
        "text/markdown" => "md",
        "text/csv" => "csv",
        "text/calendar" => "ics",
        "text/css" => "css",
        "text/x-sql" => "sql",
        "application/json" => "json",
        "application/xml" => "xml",
        "application/pdf" => "pdf",
        "application/zip" => "zip",
        "application/msword" => "doc",
        "application/vnd.openxmlformats-officedocument.wordprocessingml.document" => "docx",
        "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet" => "xlsx",
        "application/vnd.openxmlformats-officedocument.presentationml.presentation" => "pptx",
        "application/vnd.ms-excel" => "xls",
        "application/vnd.ms-powerpoint" => "ppt",
        "application/epub+zip" => "epub",
        "application/vnd.apple.pages" => "pages",
        "application/vnd.apple.numbers" => "numbers",
        "application/vnd.apple.keynote" => "key",
        "application/rtf" => "rtf",
        "application/x-rtf" => "rtf",
        "application/octet-stream" => "bin",
        "application/sql" => "sql",
        "image/jpeg" => "jpg",
        "image/jpg" => "jpg",
        "image/pjpeg" => "jpg",
        "image/png" => "png",
        "image/gif" => "gif",
        "image/webp" => "webp",
        "image/bmp" => "bmp",
        "image/tiff" => "tiff",
        "image/x-ms-bmp" => "bmp",
        "image/heic" => "heic",
        "image/heif" => "heif",
        "image/avif" => "avif",
        "image/svg+xml" => "svg",
        "image/x-icon" => "ico",
        "image/vnd.microsoft.icon" => "ico",
        "audio/mpeg" => "mp3",
        "audio/mp4" => "m4a",
        "audio/x-m4a" => "m4a",
        "audio/aac" => "aac",
        "audio/wav" => "wav",
        "audio/x-wav" => "wav",
        "audio/ogg" => "ogg",
        "audio/flac" => "flac",
        "audio/x-flac" => "flac",
        "audio/amr" => "amr",
        "audio/basic" => "au",
        "audio/aiff" => "aiff",
        "audio/x-aiff" => "aiff",
        "audio/x-ms-wma" => "wma",
        "video/mp4" => "mp4",
        "video/quicktime" => "mov",
        "video/x-msvideo" => "avi",
        "video/x-ms-wmv" => "wmv",
        "video/webm" => "webm",
        "video/mpeg" => "mpeg",
        "video/3gpp" => "3gp",
        "video/avi" => "avi",
        _ => "",
    }
}

/// Map a file extension to a MIME type. Returns `"application/octet-stream"`
/// for unknown extensions.
pub fn mime_for_extension(ext: &str) -> &'static str {
    match ext.to_ascii_lowercase().as_str() {
        "html" | "htm" => "text/html",
        "txt" | "text" | "log" => "text/plain",
        "md" | "markdown" => "text/markdown",
        "csv" => "text/csv",
        "ics" => "text/calendar",
        "css" => "text/css",
        "sql" => "application/sql",
        "json" => "application/json",
        "xml" => "application/xml",
        "pdf" => "application/pdf",
        "zip" => "application/zip",
        "doc" => "application/msword",
        "docx" => "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
        "xls" => "application/vnd.ms-excel",
        "xlsx" => "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
        "ppt" => "application/vnd.ms-powerpoint",
        "pptx" => "application/vnd.openxmlformats-officedocument.presentationml.presentation",
        "epub" => "application/epub+zip",
        "rtf" => "application/rtf",
        "jpg" | "jpeg" => "image/jpeg",
        "png" => "image/png",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "bmp" => "image/bmp",
        "tiff" | "tif" => "image/tiff",
        "heic" => "image/heic",
        "heif" => "image/heif",
        "avif" => "image/avif",
        "svg" => "image/svg+xml",
        "ico" => "image/x-icon",
        "mp3" => "audio/mpeg",
        "m4a" => "audio/mp4",
        "aac" => "audio/aac",
        "wav" => "audio/wav",
        "ogg" => "audio/ogg",
        "flac" => "audio/flac",
        "amr" => "audio/amr",
        "aiff" | "aif" => "audio/aiff",
        "au" => "audio/basic",
        "wma" => "audio/x-ms-wma",
        "mp4" | "m4v" => "video/mp4",
        "mov" => "video/quicktime",
        "avi" => "video/x-msvideo",
        "wmv" => "video/x-ms-wmv",
        "webm" => "video/webm",
        "mpeg" | "mpg" => "video/mpeg",
        "3gp" => "video/3gpp",
        _ => "application/octet-stream",
    }
}

/// True when the extension is one of the note-attachment media types the
/// importer treats as a binary resource rather than a document.
pub fn is_media_extension(ext: &str) -> bool {
    matches!(
        ext.to_ascii_lowercase().as_str(),
        "png"
            | "jpg"
            | "jpeg"
            | "gif"
            | "webp"
            | "bmp"
            | "tiff"
            | "tif"
            | "heic"
            | "heif"
            | "avif"
            | "svg"
            | "ico"
            | "mp3"
            | "m4a"
            | "aac"
            | "wav"
            | "ogg"
            | "flac"
            | "amr"
            | "aiff"
            | "aif"
            | "au"
            | "wma"
            | "mp4"
            | "m4v"
            | "mov"
            | "avi"
            | "wmv"
            | "webm"
            | "mpeg"
            | "mpg"
            | "3gp"
            | "pdf"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mime_round_trip() {
        assert_eq!(extension_for_mime("image/png"), "png");
        assert_eq!(extension_for_mime("text/html; charset=utf-8"), "html");
        assert_eq!(mime_for_extension("PNG"), "image/png");
        assert_eq!(extension_for_mime("nonsense/type"), "");
        assert_eq!(mime_for_extension("nope"), "application/octet-stream");
    }

    #[test]
    fn media_detection() {
        assert!(is_media_extension("JPG"));
        assert!(is_media_extension("pdf"));
        assert!(!is_media_extension("md"));
    }
}
