//! The page model's units, and the page tree over fixture documents.

#![allow(
    clippy::float_cmp,
    reason = "the tests compare exact Java float results"
)]

use std::collections::HashMap;
use std::rc::Rc;

use super::{Page, Rectangle, java_max, java_min, pages};
use crate::tika::pdf::cos::{Dictionary, Object, ObjectKey, Objects, PdfError, Stream};
use crate::tika::pdf::parser::load;

#[test]
fn java_min_and_max_order_signed_zeros_and_keep_nan() {
    assert!(java_min(0.0, -0.0).is_sign_negative());
    assert!(java_min(-0.0, 0.0).is_sign_negative());
    assert!(java_max(-0.0, 0.0).is_sign_positive());
    assert!(java_max(0.0, -0.0).is_sign_positive());
    assert!(java_min(f32::NAN, 1.0).is_nan());
    assert!(java_max(1.0, f32::NAN).is_nan());
    assert_eq!(java_min(2.0, 1.0), 1.0);
}

#[test]
fn rectangles_normalise_pad_and_clamp() {
    let objects = Objects::default();
    let array = [
        Object::Integer(10),
        Object::Real(crate::tika::pdf::cos::Real::from_f32(5e10)),
        Object::Name(Rc::from("x")),
    ];
    let rectangle = Rectangle::from_array(&array, &objects).expect("rectangle");
    assert_eq!(rectangle.lower_left_x, 0.0);
    assert_eq!(rectangle.upper_right_x, 10.0);
    assert_eq!(rectangle.lower_left_y, 0.0);
    assert_eq!(rectangle.upper_right_y, 2_147_483_648.0);
    assert_eq!(rectangle.width(), 10.0);
    assert!(rectangle.contains(10.0, 0.0));
    assert!(!rectangle.contains(10.5, 0.0));
}

#[test]
fn page_trees_list_every_page_in_order() {
    // Agent E's corpus, `tests/fixtures/tika/pdf.pack.zip`.
    let fixtures = crate::tika::test_fixtures::files("pdf");
    // The page counts are the "SP" lines of the image's hook logs.
    for (name, count) in [("0000.pdf", 2), ("0119.pdf", 1), ("0679.pdf", 2)] {
        let document = load(&fixtures[name]).expect("load");
        let pages = pages(&document).expect("pages");
        assert_eq!(pages.len(), count, "{name}");
        for page in &pages {
            let media_box = page.media_box(&document.objects).expect("media box");
            assert!(media_box.width() > 0.0, "{name}");
            assert_eq!(
                page.rotation(&document.objects).expect("rotation") % 90,
                0,
                "{name}"
            );
        }
    }
}

#[test]
fn repeated_indirect_contents_streams_hit_heap_limit() {
    let payload = vec![b' '; 4 * 1024 * 1024];
    let mut stream_dict = Dictionary::new();
    stream_dict.set(
        "Length",
        Object::Integer(i64::try_from(payload.len()).unwrap()),
    );
    let stream = Stream {
        dictionary: stream_dict,
        data: Rc::from(payload),
    };
    let stream_key = ObjectKey {
        number: 10,
        generation: 0,
    };
    let mut table = HashMap::new();
    table.insert(stream_key, Ok(Object::Stream(Rc::new(stream))));
    let objects = Objects { table };

    let mut page_dict = Dictionary::new();
    page_dict.set(
        "Contents",
        Object::Array(Rc::new(vec![Object::Reference(stream_key); 65])),
    );
    let page = Page::new(Object::Dictionary(Rc::new(page_dict)));
    assert!(matches!(
        page.contents(&objects),
        Err(PdfError::Undecidable(crate::tika::Undecidable::Heap, _))
    ));
}
