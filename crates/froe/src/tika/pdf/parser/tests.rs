//! Tests of the document loader against hand-made files.

use super::*;
use crate::tika::pdf::cos::{Object, ObjectKey};

#[test]
fn minimal_document() {
    let pdf = b"%PDF-1.4\n1 0 obj\n<< /Type /Catalog /Pages 2 0 R >>\nendobj\n2 0 obj\n<< /Type /Pages /Kids [] /Count 0 >>\nendobj\nxref\n0 3\n0000000000 65535 f \n0000000009 00000 n \n0000000058 00000 n \ntrailer\n<< /Size 3 /Root 1 0 R >>\nstartxref\n110\n%%EOF\n";
    let document = load(pdf).unwrap();
    assert!((document.header_version - 1.4).abs() < f32::EPSILON);
    assert_eq!(
        document.trailer.get("Root"),
        Some(&Object::Reference(ObjectKey {
            number: 1,
            generation: 0
        }))
    );
    assert!(document.objects.table.contains_key(&ObjectKey {
        number: 2,
        generation: 0
    }));
}

/// `new COSFloat(token)` against JDK 21 over `reals.txt` (made by
/// `GenPdfParser.java reals`): float bits, double bits and `longValue`,
/// or `IO` for the `IOException`.
#[test]
fn reals_as_the_jdk() {
    let text = crate::tika::test_fixtures::text("pdf-parser", "reals.txt");
    let mut failures = Vec::new();
    for line in text.lines() {
        let (token, expected) = line.split_once('\t').unwrap();
        let actual = match number::cos_float(token) {
            Ok(real) => format!(
                "{:x} {:x} {}",
                real.value.to_bits(),
                real.double.to_bits(),
                real.long
            ),
            Err(_) => "IO".to_owned(),
        };
        if actual != expected {
            failures.push(format!("{token}: {actual} (JDK {expected})"));
        }
    }
    assert!(failures.is_empty(), "{failures:#?}");
}
