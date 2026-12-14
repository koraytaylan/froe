//! The width mapping and the path model against `GeomProbe.java`'s
//! results from the pinned image (spec-java-awt-geom.md §4), plus the
//! spec's examples.
//!
//! Written clean-room; no JDK or prior-port source consulted.

use super::{Kind, Shape, transformed_width};
use crate::clean_room::{self, Case, Outcome, VectorFile};

const DIRECTORY: &str = "wp16-awt-geom";

fn float(hex: &str) -> f32 {
    f32::from_bits(u32::from_str_radix(hex, 16).expect("hex float bits"))
}

fn bits(value: f32) -> String {
    if value.is_nan() {
        "nan".to_owned()
    } else {
        format!("{:x}", value.to_bits())
    }
}

/// A `width/...` case: `w,a,b,c,d,e,f` as float bits.
fn width_case(case: &Case) -> Outcome {
    let values: Vec<f32> = case.input.split(',').map(float).collect();
    let (width, matrix) = values.split_first().expect("a width");
    let matrix: [f32; 6] = matrix.try_into().expect("a six-entry matrix");
    Outcome::returned(&bits(transformed_width(*width, &matrix)))
}

/// Builds a path from the probe's operations.
fn build(ops: &str) -> Shape {
    let mut shape = Shape::default();
    for op in ops.chars() {
        match op {
            'm' => shape.move_to(),
            'l' | 'c' => shape.draw_or_move(),
            'z' | 'Z' => {
                if shape.has_current_point() {
                    shape.close();
                }
                if op == 'Z' {
                    shape.move_to();
                }
            }
            other => panic!("unknown operation {other}"),
        }
    }
    shape
}

fn describe(shape: &Shape) -> String {
    let kind = match shape.last {
        None => '-',
        Some(Kind::Move) => 'M',
        Some(Kind::Draw) => 'D',
        Some(Kind::Close) => 'C',
    };
    format!(
        "{}:{kind}:{}",
        shape.segments,
        u8::from(shape.has_current_point())
    )
}

/// A `path/...` case: `OPS1|OPS2`.
fn path_case(case: &Case) -> Outcome {
    let (first, second) = case.input.split_once('|').expect("two paths");
    let mut one = build(first);
    let two = build(second);
    let built = describe(&one);
    one.append(two)
        .expect("test paths stay below MAX_SHAPE_SEGMENTS");
    let appended = describe(&one);
    let itself = match one.append_itself() {
        Ok(()) => format!("ok:{}", describe(&one)),
        Err(_) => "java.lang.ArrayIndexOutOfBoundsException".to_owned(),
    };
    Outcome::returned(&format!("{built};{appended};{itself}"))
}

#[test]
fn hand_picked_and_swept_widths_match_the_image() {
    clean_room::load(&format!("{DIRECTORY}/affine-width.tsv.gz"))
        .compare_prefix("width/", width_case)
        .assert_conforms();
}

#[test]
fn seeded_random_widths_match_the_image() {
    clean_room::load(&format!(
        "{DIRECTORY}/affine-width-fuzz-seed-20261210.tsv.gz"
    ))
    .compare(width_case)
    .assert_conforms();
}

#[test]
fn hand_picked_and_swept_paths_match_the_image() {
    clean_room::load(&format!("{DIRECTORY}/path2d.tsv.gz"))
        .compare(path_case)
        .assert_conforms();
}

#[test]
fn seeded_random_paths_match_the_image() {
    clean_room::load(&format!("{DIRECTORY}/path2d-fuzz-seed-20261210.tsv.gz"))
        .compare(path_case)
        .assert_conforms();
}

/// Checks every `*.tsv.gz` in `FROE_WP16_FUZZ_DIRECTORY` (the full local
/// parity corpus, process.md §4.5, not committed): `width-*` files against
/// the width mapping, `path-*` files against the path model.
#[test]
#[ignore = "runs the uncommitted 10^6-case corpus; set FROE_WP16_FUZZ_DIRECTORY"]
fn full_parity_corpus_matches_the_image() {
    let directory =
        std::env::var("FROE_WP16_FUZZ_DIRECTORY").expect("set FROE_WP16_FUZZ_DIRECTORY");
    let mut files: Vec<_> = std::fs::read_dir(&directory)
        .expect("read the corpus directory")
        .map(|entry| entry.expect("a directory entry").path())
        .filter(|path| path.to_string_lossy().ends_with(".tsv.gz"))
        .collect();
    files.sort();
    assert!(!files.is_empty(), "no corpus files in {directory}");
    let mut cases = 0;
    for path in files {
        let name = path.file_name().expect("a file name").to_string_lossy();
        let implementation = if name.starts_with("width") {
            width_case
        } else {
            path_case
        };
        let file: VectorFile = clean_room::load(path.to_str().expect("a UTF-8 path"));
        cases += file.cases.len();
        file.compare(implementation).assert_conforms();
    }
    eprintln!("{cases} cases conform");
}

#[test]
fn spec_width_examples() {
    let width = |w: f32, matrix: [f32; 6]| transformed_width(w, &matrix);
    #[expect(
        clippy::cast_possible_truncation,
        reason = "the expected value narrows like Java's (float)"
    )]
    let identity_like = (500.0 * (f64::from(0.001_f32) * 1000.0)) as f32;
    assert_eq!(
        width(500.0, [0.001, 0.0, 0.0, 0.001, 0.0, 0.0]).to_bits(),
        identity_like.to_bits()
    );
    assert_ne!(identity_like.to_bits(), 500.0_f32.to_bits());
    assert_eq!(
        width(2.0, [1.0, 0.0, 0.0, 1.0, 5.0, 0.0]).to_bits(),
        2005.0_f32.to_bits()
    );
    assert_eq!(
        width(2.0, [0.0, 1.0, 1.0, 0.0, 0.0, 0.0]).to_bits(),
        0.0_f32.to_bits()
    );
    assert_eq!(
        width(2.0, [0.002, 0.0, 0.5, 0.001, 0.0, 0.0]).to_bits(),
        4.0_f32.to_bits()
    );
    assert!(width(2.0, [f32::NAN, 0.0, 0.0, 0.001, 0.0, 0.0]).is_nan());
    assert!(width(2.0, [0.0, 1.0, f32::NAN, 0.0, 0.0, 0.0]).is_nan());
    // -0.0 survives where no +0.0 term is added.
    assert_eq!(
        width(-0.0, [1.0, 0.0, 0.0, 1.0, -0.0, 0.0]).to_bits(),
        (-0.0_f32).to_bits()
    );
    assert_eq!(
        width(-0.0, [0.001, 0.0, 0.0, 0.001, 0.0, 1.0]).to_bits(),
        0.0_f32.to_bits()
    );
}

#[test]
fn spec_path_examples() {
    let mut shape = Shape::default();
    assert!(shape.append_itself().is_ok());
    shape.move_to();
    shape.move_to();
    assert_eq!(describe(&shape), "1:M:1");
    assert!(shape.append_itself().is_ok());
    shape.draw();
    assert!(shape.append_itself().is_err());
    shape.close();
    shape.close();
    assert_eq!(describe(&shape), "3:C:1");
    let mut other = build("mlZ");
    other
        .append(build("ml"))
        .expect("example path stays below MAX_SHAPE_SEGMENTS");
    assert_eq!(describe(&other), "5:D:1");
}

#[test]
fn append_rejects_overflow_and_exceeding_segment_cap() {
    let mut shape = Shape {
        segments: super::MAX_SHAPE_SEGMENTS,
        last: Some(Kind::Draw),
    };
    let one = build("ml");
    assert!(matches!(
        shape.append(one),
        Err(crate::tika::pdf::cos::PdfError::Undecidable(
            crate::tika::Undecidable::Heap,
            _
        ))
    ));

    let mut near_max = Shape {
        segments: usize::MAX,
        last: Some(Kind::Draw),
    };
    assert!(matches!(
        near_max.append(one),
        Err(crate::tika::pdf::cos::PdfError::Undecidable(
            crate::tika::Undecidable::Heap,
            _
        ))
    ));
}
