use super::*;

const SAMPLE: &str = r#"<?xml version="1.0" encoding="utf-8"?>
<d:multistatus xmlns:d="DAV:" xmlns:nc="http://nextcloud.org/ns">
 <d:response>
  <d:href>/remote.php/dav/files/me/Notes/</d:href>
  <d:propstat>
   <d:prop><d:resourcetype><d:collection/></d:resourcetype><d:getetag>&quot;5c9&quot;</d:getetag></d:prop>
   <d:status>HTTP/1.1 200 OK</d:status>
  </d:propstat>
 </d:response>
 <d:response>
  <d:href>/remote.php/dav/files/me/Notes/a%20&amp;%20b.md</d:href>
  <d:propstat>
   <d:prop><d:getetag>"abc"</d:getetag><d:getcontentlength>42</d:getcontentlength><d:resourcetype/></d:prop>
   <d:status>HTTP/1.1 200 OK</d:status>
  </d:propstat>
  <d:propstat><d:prop><nc:has-preview/></d:prop><d:status>HTTP/1.1 404 Not Found</d:status></d:propstat>
 </d:response>
</d:multistatus>"#;

#[test]
fn reads_the_three_properties_whatever_the_namespace_is_spelled() {
    let entries = parse(SAMPLE.as_bytes()).unwrap();
    assert_eq!(
        entries,
        vec![
            Entry {
                href: "/remote.php/dav/files/me/Notes/".into(),
                etag: Some("\"5c9\"".into()),
                size: None,
                collection: true,
            },
            Entry {
                href: "/remote.php/dav/files/me/Notes/a%20&%20b.md".into(),
                etag: Some("\"abc\"".into()),
                size: Some(42),
                collection: false,
            },
        ]
    );
    // No prefix at all, and the default namespace in upper case.
    let plain = r#"<multistatus xmlns="DAV:"><response><href>/d/x.json</href>
        <propstat><prop><getetag>W/&quot;7&quot;</getetag><getcontentlength>0</getcontentlength>
        <resourcetype/></prop></propstat></response></multistatus>"#;
    assert_eq!(
        parse(plain.as_bytes()).unwrap(),
        vec![Entry {
            href: "/d/x.json".into(),
            etag: Some("W/\"7\"".into()),
            size: Some(0),
            collection: false,
        }]
    );
    // A server that answers nothing about a file still lists it.
    let bare = b"<D:multistatus xmlns:D='DAV:'><D:response><D:href>/d/f/</D:href></D:response></D:multistatus>";
    assert_eq!(
        parse(bare).unwrap()[0],
        Entry {
            href: "/d/f/".into(),
            ..Entry::default()
        }
    );
}

#[test]
fn entities_and_text_sections_are_resolved_but_nothing_else_is() {
    let body = br#"<multistatus xmlns="DAV:"><response>
        <href>/d/caf&#233; &#x41;.md<![CDATA[ &amp; more]]></href>
        <propstat><prop><getetag><![CDATA["a<b"]]>]]&gt;</getetag></prop></propstat>
        </response></multistatus>"#;
    let entries = parse(body).unwrap();
    assert_eq!(entries[0].href, "/d/café A.md &amp; more");
    assert_eq!(entries[0].etag.as_deref(), Some("\"a<b\"]]>"));
    // A reference XML does not define, or one that is not a character, is
    // text and not a lookup.
    assert_eq!(
        unescape(b"&unknown; &#xZZ; &#; &#1114112; &#xD800;"),
        "&unknown; &#xZZ; &#; &#1114112; &#xD800;"
    );
}

#[test]
fn a_document_that_is_not_whole_is_refused() {
    let whole = SAMPLE.as_bytes();
    for cut in [10, whole.len() / 2, whole.len() - 12] {
        assert!(parse(&whole[..cut]).is_err(), "cut at {cut}");
    }
    assert!(parse(b"<multistatus><response><href>a</href></wrong></multistatus>").is_err());
    assert!(parse(b"<multistatus></multistatus><response></multistatus>").is_err());
    assert!(parse(b"<a><response><response></response></response></a>").is_err());
    assert!(parse(b"").unwrap().is_empty());
}

#[test]
fn deep_nesting_and_endless_markup_are_refused() {
    let depth = "<a>".repeat(MAX_DEPTH + 1) + &"</a>".repeat(MAX_DEPTH + 1);
    assert!(parse(depth.as_bytes()).unwrap_err().contains("nested"));
    let wide = "<a/>".repeat(MAX_ELEMENTS + 1);
    assert!(parse(wide.as_bytes()).is_err());
    // A long name is not an element.
    assert!(parse(
        format!(
            "<{}></{}>",
            "a".repeat(MAX_NAME + 1),
            "a".repeat(MAX_NAME + 1)
        )
        .as_bytes()
    )
    .is_err());
}

#[test]
fn a_document_type_is_skipped_and_its_entities_are_never_followed() {
    let hostile = br#"<!DOCTYPE multistatus [ <!ENTITY outside SYSTEM "file:///etc/passwd"> <!ELEMENT response ANY> ]>
<multistatus xmlns="DAV:"><response><href>/d/&outside;</href>
<propstat><prop><getetag>&outside;</getetag></prop></propstat></response></multistatus>"#;
    let entries = parse(hostile).unwrap();
    assert_eq!(entries[0].href, "/d/&outside;");
    assert_eq!(entries[0].etag.as_deref(), Some("&outside;"));
    // A comment holding markup is not markup.
    let commented = b"<multistatus><!-- <response><href>no</href></response> --><response><href>/yes</href></response></multistatus>";
    assert_eq!(parse(commented).unwrap()[0].href, "/yes");
}
