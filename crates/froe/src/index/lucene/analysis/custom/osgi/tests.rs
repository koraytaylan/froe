//! Answers the image's `oak-lucene` loader gave in the probe.

use super::{ClassFailure, find_class, for_name, resource};

/// The exception chain of a failed `Class.forName`.
fn failure(name: &str) -> String {
    match for_name(name) {
        Err(ClassFailure::Exception(exception) | ClassFailure::Error(exception)) => {
            exception.to_string()
        }
        other => panic!("{name}: {other:?}"),
    }
}

#[test]
fn resources_resolve_by_package_wiring() {
    let head: &[u8] = &[0xca, 0xfe, 0xba, 0xbe];
    assert_eq!(resource("java/lang/Object.class"), Some(head));
    assert_eq!(resource("java/lang/"), None);
    assert_eq!(resource(""), None);
    assert_eq!(resource("org"), Some(&[][..]));
    assert_eq!(resource("META-INF/"), Some(&[][..]));
    let stop = "org/apache/lucene/analysis/snowball/english_stop.txt";
    assert!(resource(stop).is_some_and(|bytes| bytes.len() > 100));
    assert_eq!(resource(&format!("/{stop}")), resource(stop));
    assert_eq!(
        resource("org/apache/tika/mime/tika-mimetypes.xml").map(<[u8]>::len),
        Some(271_740)
    );
    assert_eq!(resource("org/osgi/framework/Bundle.class"), Some(head));
}

#[test]
fn classes_resolve_by_package_wiring() {
    assert!(for_name("java.lang.String").is_ok());
    assert!(for_name("[[I").is_ok());
    assert_eq!(
        failure("java.nosuch.X"),
        "java.lang.ClassNotFoundException: java.nosuch.X"
    );
    assert_eq!(
        failure("org.example.X"),
        "java.lang.ClassNotFoundException: org.example.X not found by org.apache.jackrabbit.oak-lucene [115]"
    );
    assert_eq!(
        failure("sun.reflect.GeneratedX"),
        "java.lang.ClassNotFoundException: Unable to load class 'sun.reflect.GeneratedX'"
    );
    assert!(
        failure("org.apache.lucene.queryparser.xml.builders.DuplicateFilterBuilder").starts_with(
            "java.lang.NoClassDefFoundError: org/apache/lucene/sandbox/queries/DuplicateFilter"
        )
    );
    assert!(
        for_name("[Lorg.apache.lucene.queryparser.xml.builders.DuplicateFilterBuilder;").is_ok()
    );
}

#[test]
fn find_class_casts_and_wraps() {
    let Err(ClassFailure::Exception(exception)) = find_class("java.lang.String", |_| false) else {
        panic!("String is no subclass of anything asked");
    };
    assert_eq!(
        exception.to_string(),
        "java.lang.RuntimeException: Cannot load class: java.lang.String | java.lang.ClassCastException: class java.lang.String"
    );
}
