//! The image's default detector against froe's port
//! (`froe::tika::mime::detect`), over the vectors in
//! `tests/fixtures/tika/mime.zip` (or the loose `mime/` directory): each
//! `NAME.bin` is the `resourceName` on its first line, then the content;
//! `NAME.expected` is the type the running image detected (see the README
//! under `tests/fixtures/tika/mime/`).

#[allow(dead_code, reason = "the shared module also serves the parser corpora")]
mod tika_leaf;

use std::collections::BTreeMap;

/// Every vector as `(name, bytes)`.
fn files() -> BTreeMap<String, Vec<u8>> {
    let archive = tika_leaf::root().join("mime.zip");
    if archive.exists() {
        return froe::tika::zip::read_archive(&std::fs::read(&archive).unwrap())
            .unwrap()
            .into_iter()
            .collect();
    }
    std::fs::read_dir(tika_leaf::root().join("mime"))
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .map(|path| {
            let name = path.file_name().unwrap().to_string_lossy().into_owned();
            (name, std::fs::read(&path).unwrap())
        })
        .collect()
}

#[test]
fn mime_detection_matches_the_images_detector() {
    let charsets = froe::java_charset::JdkCharsets;
    let files = files();
    let (mut agreed, mut refused, mut differing) = (0, Vec::new(), Vec::new());
    for (name, bytes) in &files {
        let Some(stem) = name.strip_suffix(".bin") else {
            continue;
        };
        let expected = String::from_utf8(files[&format!("{stem}.expected")].clone()).unwrap();
        let newline = bytes.iter().position(|&b| b == b'\n').unwrap();
        let resource = std::str::from_utf8(&bytes[..newline]).unwrap();
        let content = &bytes[newline + 1..];
        let resource = (!resource.is_empty()).then_some(resource);
        match froe::tika::mime::detect(content, resource, &charsets) {
            Ok(detected) if detected == expected => agreed += 1,
            Ok(detected) => differing.push(format!("{name}: {detected} != {expected}")),
            Err(reason) => refused.push(format!("{name}: {reason:?}")),
        }
    }
    eprintln!("mime: {agreed} agreed, {} refused", refused.len());
    for line in &refused {
        eprintln!("refused {line}");
    }
    assert!(
        differing.is_empty(),
        "{} differ:\n{}",
        differing.len(),
        differing.join("\n")
    );
    assert!(agreed >= 500, "only {agreed} vectors agreed");
    assert!(refused.is_empty(), "{} refused", refused.len());
}
