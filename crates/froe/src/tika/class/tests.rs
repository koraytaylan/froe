use super::parse_class;
use super::{ExceptionsState, MAX_EXCEPTIONS_ENTRIES, Reader, read_exceptions};
use crate::java_charset::JdkCharsets;
use crate::tika::class::types::Type;
use crate::tika::sink::Halt;
use crate::tika::{ExtractionError, Metadata, Options, Undecidable};
use std::rc::Rc;

fn push_utf8(out: &mut Vec<u8>, s: &str) {
    out.push(1);
    out.extend_from_slice(&(s.len() as u16).to_be_bytes());
    out.extend_from_slice(s.as_bytes());
}

fn build_dynamic_dag_class(levels: u16) -> Vec<u8> {
    let mut class = Vec::new();
    class.extend_from_slice(&0xCAFE_BABE_u32.to_be_bytes());
    class.extend_from_slice(&0_u16.to_be_bytes());
    class.extend_from_slice(&55_u16.to_be_bytes());
    let cp_count = 14 + levels;
    class.extend_from_slice(&cp_count.to_be_bytes());
    push_utf8(&mut class, "Test"); // #1
    class.extend_from_slice(&[7, 0, 1]); // #2 Class(#1)
    push_utf8(&mut class, "java/lang/Object"); // #3
    class.extend_from_slice(&[7, 0, 3]); // #4 Class(#3)
    push_utf8(&mut class, "BootstrapMethods"); // #5
    push_utf8(&mut class, "ConstantValue"); // #6
    push_utf8(&mut class, "f"); // #7
    push_utf8(&mut class, "Ljava/lang/Object;"); // #8
    class.extend_from_slice(&[12, 0, 7, 0, 8]); // #9 NameAndType
    class.extend_from_slice(&[15, 6, 0, 11]); // #10 MethodHandle(6, #11)
    class.extend_from_slice(&[10, 0, 4, 0, 9]); // #11 Methodref(#4, #9)
    push_utf8(&mut class, "x"); // #12
    class.extend_from_slice(&[8, 0, 12]); // #13 String(#12)
    for level in 0..levels {
        class.push(17); // CONSTANT_Dynamic
        class.extend_from_slice(&level.to_be_bytes());
        class.extend_from_slice(&9_u16.to_be_bytes());
    }
    // access_flags, this_class, super_class, interfaces_count
    class.extend_from_slice(&0x0021_u16.to_be_bytes());
    class.extend_from_slice(&2_u16.to_be_bytes());
    class.extend_from_slice(&4_u16.to_be_bytes());
    class.extend_from_slice(&0_u16.to_be_bytes());
    // fields_count = 1
    class.extend_from_slice(&1_u16.to_be_bytes());
    class.extend_from_slice(&0x0018_u16.to_be_bytes()); // ACC_STATIC | ACC_FINAL
    class.extend_from_slice(&7_u16.to_be_bytes());
    class.extend_from_slice(&8_u16.to_be_bytes());
    class.extend_from_slice(&1_u16.to_be_bytes()); // attributes_count
    class.extend_from_slice(&6_u16.to_be_bytes()); // ConstantValue
    class.extend_from_slice(&2_u32.to_be_bytes());
    class.extend_from_slice(&14_u16.to_be_bytes()); // level 0 dynamic
    // methods_count = 0
    class.extend_from_slice(&0_u16.to_be_bytes());
    // class attributes_count = 1 (BootstrapMethods)
    class.extend_from_slice(&1_u16.to_be_bytes());
    class.extend_from_slice(&5_u16.to_be_bytes());
    class.extend_from_slice(&(2 + u32::from(levels) * 8).to_be_bytes());
    class.extend_from_slice(&levels.to_be_bytes());
    for level in 0..levels {
        let arg = if level + 1 == levels {
            13
        } else {
            14 + level + 1
        };
        class.extend_from_slice(&10_u16.to_be_bytes()); // MethodHandle #10
        class.extend_from_slice(&2_u16.to_be_bytes()); // 2 arguments
        class.extend_from_slice(&arg.to_be_bytes());
        class.extend_from_slice(&arg.to_be_bytes());
    }
    class
}

fn build_wide_method_descriptor_class(arg_count: usize) -> Vec<u8> {
    let mut desc = String::with_capacity(arg_count * 2 + 3);
    desc.push('(');
    for _ in 0..arg_count {
        desc.push_str("L;");
    }
    desc.push_str(")V");
    let mut class = Vec::new();
    class.extend_from_slice(&0xCAFE_BABE_u32.to_be_bytes());
    class.extend_from_slice(&0_u16.to_be_bytes());
    class.extend_from_slice(&55_u16.to_be_bytes());
    class.extend_from_slice(&7_u16.to_be_bytes());
    push_utf8(&mut class, "WideMethod"); // #1
    class.extend_from_slice(&[7, 0, 1]); // #2 Class(#1)
    push_utf8(&mut class, "java/lang/Object"); // #3
    class.extend_from_slice(&[7, 0, 3]); // #4 Class(#3)
    push_utf8(&mut class, "m"); // #5
    push_utf8(&mut class, &desc); // #6
    class.extend_from_slice(&0x0021_u16.to_be_bytes());
    class.extend_from_slice(&2_u16.to_be_bytes());
    class.extend_from_slice(&4_u16.to_be_bytes());
    class.extend_from_slice(&0_u16.to_be_bytes()); // interfaces
    class.extend_from_slice(&0_u16.to_be_bytes()); // fields
    class.extend_from_slice(&1_u16.to_be_bytes()); // methods
    class.extend_from_slice(&0x0001_u16.to_be_bytes()); // ACC_PUBLIC
    class.extend_from_slice(&5_u16.to_be_bytes());
    class.extend_from_slice(&6_u16.to_be_bytes());
    class.extend_from_slice(&0_u16.to_be_bytes()); // method attrs
    class.extend_from_slice(&0_u16.to_be_bytes()); // class attrs
    class
}

#[test]
fn thirty_level_constant_dynamic_dag_returns_undecidable_heap() {
    let class = build_dynamic_dag_class(30);
    let mut metadata = Metadata::new();
    let options = Options {
        write_limit: None,
        charsets: &JdkCharsets,
    };
    let err = parse_class(&class, "application/java-vm", &mut metadata, options).unwrap_err();
    assert!(
        matches!(
            err,
            ExtractionError::Undecidable {
                cause: Undecidable::Heap,
                ..
            }
        ),
        "unexpected error: {err:?}"
    );
}

#[test]
fn wide_method_descriptor_shares_buffer_without_quadratic_allocation() {
    let mut desc: Vec<u16> = vec![u16::from(b'(')];
    for _ in 0..32_766 {
        desc.push(u16::from(b'L'));
        desc.push(u16::from(b';'));
    }
    desc.push(u16::from(b')'));
    desc.push(u16::from(b'V'));
    let args = Type::argument_types(&desc).expect("argument_types succeeds");
    assert_eq!(args.len(), 32_766);

    let class = build_wide_method_descriptor_class(32_766);
    let mut metadata = Metadata::new();
    let options = Options {
        write_limit: None,
        charsets: &JdkCharsets,
    };
    let out = parse_class(&class, "application/java-vm", &mut metadata, options)
        .expect("65 KB method descriptor parses cleanly");
    assert!(out.to_string_lossy().contains("public void m("));
}

fn build_repeated_interface_and_exceptions_class(
    interface_count: u16,
    exception_count: u16,
) -> Vec<u8> {
    let large_name = "I".repeat(60_000);
    let mut class = Vec::new();
    class.extend_from_slice(&0xCAFE_BABE_u32.to_be_bytes());
    class.extend_from_slice(&0_u16.to_be_bytes());
    class.extend_from_slice(&55_u16.to_be_bytes());
    class.extend_from_slice(&10_u16.to_be_bytes()); // cp_count
    push_utf8(&mut class, "RepeatedRefs"); // #1
    class.extend_from_slice(&[7, 0, 1]); // #2 Class(#1)
    push_utf8(&mut class, "java/lang/Object"); // #3
    class.extend_from_slice(&[7, 0, 3]); // #4 Class(#3)
    push_utf8(&mut class, &large_name); // #5
    class.extend_from_slice(&[7, 0, 5]); // #6 Class(#5)
    push_utf8(&mut class, "m"); // #7
    push_utf8(&mut class, "()V"); // #8
    push_utf8(&mut class, "Exceptions"); // #9
    // access_flags, this_class, super_class, interfaces_count
    class.extend_from_slice(&0x0021_u16.to_be_bytes());
    class.extend_from_slice(&2_u16.to_be_bytes());
    class.extend_from_slice(&4_u16.to_be_bytes());
    class.extend_from_slice(&interface_count.to_be_bytes());
    for _ in 0..interface_count {
        class.extend_from_slice(&6_u16.to_be_bytes());
    }
    // fields_count = 0
    class.extend_from_slice(&0_u16.to_be_bytes());
    // methods_count = 1
    class.extend_from_slice(&1_u16.to_be_bytes());
    class.extend_from_slice(&0x0001_u16.to_be_bytes()); // ACC_PUBLIC
    class.extend_from_slice(&7_u16.to_be_bytes());
    class.extend_from_slice(&8_u16.to_be_bytes());
    if exception_count > 0 {
        class.extend_from_slice(&1_u16.to_be_bytes()); // method attrs
        class.extend_from_slice(&9_u16.to_be_bytes()); // Exceptions
        let attr_len = 2 + u32::from(exception_count) * 2;
        class.extend_from_slice(&attr_len.to_be_bytes());
        class.extend_from_slice(&exception_count.to_be_bytes());
        for _ in 0..exception_count {
            class.extend_from_slice(&6_u16.to_be_bytes());
        }
    } else {
        class.extend_from_slice(&0_u16.to_be_bytes());
    }
    // class attrs
    class.extend_from_slice(&0_u16.to_be_bytes());
    class
}

#[test]
fn repeated_interface_and_exception_references_intern_constant_utf8() {
    // Verify Reader interns repeated CONSTANT_Utf8 lookups into one Rc<[u16]>.
    let class = build_repeated_interface_and_exceptions_class(u16::MAX, 0);
    let reader = Reader::new(&class).expect("valid class");
    let first = reader
        .class(reader.header.wrapping_add(8))
        .expect("first interface")
        .expect("non-null");
    let second = reader
        .class(reader.header.wrapping_add(10))
        .expect("second interface")
        .expect("non-null");
    assert!(Rc::ptr_eq(&first, &second));

    // 65,535 repeated interfaces referencing one 60 KB CONSTANT_Class.
    let mut metadata = Metadata::new();
    let options = Options {
        write_limit: None,
        charsets: &JdkCharsets,
    };
    let err = parse_class(&class, "application/java-vm", &mut metadata, options).unwrap_err();
    assert!(matches!(err, ExtractionError::Failed { .. }), "{err:?}");

    // 65,535 repeated Exceptions referencing one 60 KB CONSTANT_Class.
    let exc_class = build_repeated_interface_and_exceptions_class(0, u16::MAX);
    let mut metadata = Metadata::new();
    let options = Options {
        write_limit: None,
        charsets: &JdkCharsets,
    };
    let err = parse_class(&exc_class, "application/java-vm", &mut metadata, options).unwrap_err();
    assert!(matches!(err, ExtractionError::Failed { .. }), "{err:?}");
}

#[test]
fn distinct_utf8_entries_exceeding_budget_return_undecidable_heap() {
    let entry_len = 65_000_usize;
    let payload = "A".repeat(entry_len);
    // 520 distinct entries * 65,000 * 2 bytes = 67.6 MB > 64 MiB (67,108,864 bytes).
    let entries = 520_u16;
    let mut class = Vec::new();
    class.extend_from_slice(&0xCAFE_BABE_u32.to_be_bytes());
    class.extend_from_slice(&0_u16.to_be_bytes());
    class.extend_from_slice(&55_u16.to_be_bytes());
    let cp_count = 5 + entries;
    class.extend_from_slice(&cp_count.to_be_bytes());
    push_utf8(&mut class, "ManyUtf8"); // #1
    class.extend_from_slice(&[7, 0, 1]); // #2 Class(#1)
    push_utf8(&mut class, "java/lang/Object"); // #3
    class.extend_from_slice(&[7, 0, 3]); // #4 Class(#3)
    for _ in 0..entries {
        push_utf8(&mut class, &payload);
    }
    class.extend_from_slice(&0x0021_u16.to_be_bytes());
    class.extend_from_slice(&2_u16.to_be_bytes());
    class.extend_from_slice(&4_u16.to_be_bytes());
    class.extend_from_slice(&0_u16.to_be_bytes()); // interfaces
    class.extend_from_slice(&0_u16.to_be_bytes()); // fields
    class.extend_from_slice(&0_u16.to_be_bytes()); // methods
    class.extend_from_slice(&0_u16.to_be_bytes()); // class attrs

    let reader = Reader::new(&class).expect("valid class");
    let mut hit = None;
    for idx in 5..i32::from(cp_count) {
        if let Err(err) = reader.utf_entry(idx) {
            hit = Some(err);
            break;
        }
    }
    assert!(
        matches!(
            hit,
            Some(Halt::Error(ExtractionError::Undecidable {
                cause: Undecidable::Heap,
                ..
            }))
        ),
        "expected Undecidable::Heap, got {hit:?}"
    );
}

fn build_looping_synthetic_exceptions_class() -> Vec<u8> {
    let mut class = Vec::new();
    class.extend_from_slice(&0xCAFE_BABE_u32.to_be_bytes());
    class.extend_from_slice(&0_u16.to_be_bytes());
    class.extend_from_slice(&55_u16.to_be_bytes());
    class.extend_from_slice(&11_u16.to_be_bytes()); // cp_count
    push_utf8(&mut class, "SynthLoop"); // #1
    class.extend_from_slice(&[7, 0, 1]); // #2 Class(#1)
    push_utf8(&mut class, "java/lang/Object"); // #3
    class.extend_from_slice(&[7, 0, 3]); // #4 Class(#3)
    push_utf8(&mut class, "m"); // #5
    push_utf8(&mut class, "()V"); // #6
    push_utf8(&mut class, "Synthetic"); // #7
    push_utf8(&mut class, "Exceptions"); // #8
    push_utf8(&mut class, &"E".repeat(60_000)); // #9
    class.extend_from_slice(&[7, 0, 9]); // #10 Class(#9)
    class.extend_from_slice(&0x0021_u16.to_be_bytes());
    class.extend_from_slice(&2_u16.to_be_bytes());
    class.extend_from_slice(&4_u16.to_be_bytes());
    class.extend_from_slice(&0_u16.to_be_bytes()); // interfaces
    class.extend_from_slice(&0_u16.to_be_bytes()); // fields
    class.extend_from_slice(&u16::MAX.to_be_bytes()); // 65,535 methods
    // Method 0 at M0: access = 0 (first_attribute_offset reads this as class attr_count=0)
    class.extend_from_slice(&0x0000_u16.to_be_bytes());
    class.extend_from_slice(&5_u16.to_be_bytes()); // name
    class.extend_from_slice(&6_u16.to_be_bytes()); // desc
    class.extend_from_slice(&2_u16.to_be_bytes()); // attributes_count = 2
    // Attr 0: Synthetic (length = 0)
    class.extend_from_slice(&7_u16.to_be_bytes());
    class.extend_from_slice(&0_u32.to_be_bytes());
    // Attr 1: Exceptions (length = -20 -> jumps back to M0)
    class.extend_from_slice(&8_u16.to_be_bytes());
    class.extend_from_slice(&(-20_i32).to_be_bytes());
    class.extend_from_slice(&u16::MAX.to_be_bytes()); // 65,535 exceptions
    for _ in 0..u16::MAX {
        class.extend_from_slice(&10_u16.to_be_bytes());
    }
    class
}

fn build_overlapping_synthetic_exceptions_class(per_method_exc: u16) -> Vec<u8> {
    let mut class = Vec::new();
    class.extend_from_slice(&0xCAFE_BABE_u32.to_be_bytes());
    class.extend_from_slice(&0_u16.to_be_bytes());
    class.extend_from_slice(&55_u16.to_be_bytes());
    let cp_count = 4097_u16;
    class.extend_from_slice(&cp_count.to_be_bytes());
    push_utf8(&mut class, "Test"); // #1 (len=4 -> valid utf_entry(4))
    class.extend_from_slice(&[7, 0, 1]); // #2 Class(#1)
    push_utf8(&mut class, "java/lang/Object"); // #3
    class.extend_from_slice(&[7, 0, 3]); // #4 Class(#3)
    push_utf8(&mut class, "()V"); // #5 (len=3 -> valid utf_entry(3))
    push_utf8(&mut class, "Exceptions"); // #6 (len=10 -> valid utf_entry(10))
    for _ in 7..cp_count {
        class.extend_from_slice(&[7, 0, 3]); // Class(#3)
    }
    class.extend_from_slice(&0x0021_u16.to_be_bytes());
    class.extend_from_slice(&2_u16.to_be_bytes());
    class.extend_from_slice(&4_u16.to_be_bytes());
    class.extend_from_slice(&0_u16.to_be_bytes()); // interfaces
    class.extend_from_slice(&0_u16.to_be_bytes()); // fields
    class.extend_from_slice(&u16::MAX.to_be_bytes()); // 65,535 methods
    for idx in 0..u16::MAX {
        class.extend_from_slice(&0x1000_u16.to_be_bytes()); // ACC_SYNTHETIC (#4096)
        class.extend_from_slice(&1_u16.to_be_bytes()); // name
        class.extend_from_slice(&5_u16.to_be_bytes()); // desc
        class.extend_from_slice(&1_u16.to_be_bytes()); // attr_count = 1
        class.extend_from_slice(&6_u16.to_be_bytes()); // Exceptions
        let attr_len = if idx + 1 == u16::MAX {
            2 + u32::from(per_method_exc) * 2
        } else {
            2
        };
        class.extend_from_slice(&attr_len.to_be_bytes());
        class.extend_from_slice(&per_method_exc.to_be_bytes());
    }
    for _ in 0..per_method_exc {
        class.extend_from_slice(&4_u16.to_be_bytes());
    }
    class.extend_from_slice(&0_u16.to_be_bytes()); // class attrs
    class
}

#[test]
fn synthetic_methods_with_overlapping_exceptions_complete_or_halt_without_oom() {
    // 1. Memoization of decoded Exceptions lists by offset via Rc.
    let exc_class = build_repeated_interface_and_exceptions_class(0, 100);
    let mut reader = Reader::new(&exc_class).expect("valid class");
    let first_attr = reader.first_attribute_offset().expect("first attr");
    // Method starts at header + 8 (interfaces=0) + 2 (fields=0) + 2 (methods_count).
    let exc_payload = first_attr - 2 - (2 + 100 * 2);
    let mut state = ExceptionsState::default();
    let list_a = read_exceptions(&reader, exc_payload, &mut state).expect("first read");
    let list_b = read_exceptions(&reader, exc_payload, &mut state).expect("cached read");
    assert!(Rc::ptr_eq(&list_a, &list_b));
    assert_eq!(state.entries, 100);

    // 2. 65,535 synthetic methods looping over the same Exceptions attribute complete cleanly.
    let loop_class = build_looping_synthetic_exceptions_class();
    let mut metadata = Metadata::new();
    let options = Options {
        write_limit: None,
        charsets: &JdkCharsets,
    };
    let out = parse_class(&loop_class, "application/java-vm", &mut metadata, options)
        .expect("65,535 synthetic methods looping over shared Exceptions complete");
    assert!(!out.to_string_lossy().contains("throws"));

    // 3. 65,535 distinct synthetic methods with overlapping Exceptions exceed MAX_EXCEPTIONS_ENTRIES
    //    and cleanly halt with Undecidable::Heap without OOM.
    let per_method_exc = 4_000_u16;
    assert!(usize::from(u16::MAX) * usize::from(per_method_exc) > MAX_EXCEPTIONS_ENTRIES);
    let overlap_class = build_overlapping_synthetic_exceptions_class(per_method_exc);
    let mut metadata = Metadata::new();
    let options = Options {
        write_limit: None,
        charsets: &JdkCharsets,
    };
    let err = parse_class(
        &overlap_class,
        "application/java-vm",
        &mut metadata,
        options,
    )
    .unwrap_err();
    assert!(
        matches!(
            err,
            ExtractionError::Undecidable {
                cause: Undecidable::Heap,
                ..
            }
        ),
        "expected Undecidable::Heap, got {err:?}"
    );
}

fn build_many_constant_value_fields_class(
    field_count: u16,
    field_access: u16,
    bootstrap_args: u16,
) -> Vec<u8> {
    let payload = "S".repeat(60_000);
    let mut class = Vec::new();
    class.extend_from_slice(&0xCAFE_BABE_u32.to_be_bytes());
    class.extend_from_slice(&0_u16.to_be_bytes());
    class.extend_from_slice(&55_u16.to_be_bytes());
    class.extend_from_slice(&15_u16.to_be_bytes()); // cp_count
    push_utf8(&mut class, "ManyConst"); // #1
    class.extend_from_slice(&[7, 0, 1]); // #2 Class(#1)
    push_utf8(&mut class, "java/lang/Object"); // #3
    class.extend_from_slice(&[7, 0, 3]); // #4 Class(#3)
    push_utf8(&mut class, "BootstrapMethods"); // #5
    push_utf8(&mut class, "ConstantValue"); // #6
    push_utf8(&mut class, "f"); // #7
    push_utf8(&mut class, "Ljava/lang/Object;"); // #8
    class.extend_from_slice(&[12, 0, 7, 0, 8]); // #9 NameAndType
    class.extend_from_slice(&[15, 6, 0, 11]); // #10 MethodHandle(6, #11)
    class.extend_from_slice(&[10, 0, 4, 0, 9]); // #11 Methodref(#4, #9)
    push_utf8(&mut class, &payload); // #12
    class.extend_from_slice(&[8, 0, 12]); // #13 String(#12)
    class.push(17); // #14 CONSTANT_Dynamic
    class.extend_from_slice(&0_u16.to_be_bytes()); // bootstrap_method_attr_index
    class.extend_from_slice(&9_u16.to_be_bytes()); // NameAndType
    // access_flags, this_class, super_class, interfaces_count
    class.extend_from_slice(&0x0021_u16.to_be_bytes());
    class.extend_from_slice(&2_u16.to_be_bytes());
    class.extend_from_slice(&4_u16.to_be_bytes());
    class.extend_from_slice(&0_u16.to_be_bytes());
    // fields_count
    class.extend_from_slice(&field_count.to_be_bytes());
    for _ in 0..field_count {
        class.extend_from_slice(&field_access.to_be_bytes());
        class.extend_from_slice(&7_u16.to_be_bytes()); // name
        class.extend_from_slice(&8_u16.to_be_bytes()); // descriptor
        class.extend_from_slice(&1_u16.to_be_bytes()); // attributes_count
        class.extend_from_slice(&6_u16.to_be_bytes()); // ConstantValue
        class.extend_from_slice(&2_u32.to_be_bytes());
        class.extend_from_slice(&14_u16.to_be_bytes()); // #14 CONSTANT_Dynamic
    }
    // methods_count = 0
    class.extend_from_slice(&0_u16.to_be_bytes());
    // class attributes_count = 1 (BootstrapMethods)
    class.extend_from_slice(&1_u16.to_be_bytes());
    class.extend_from_slice(&5_u16.to_be_bytes());
    let bsm_len = 2 + 4 + u32::from(bootstrap_args) * 2;
    class.extend_from_slice(&bsm_len.to_be_bytes());
    class.extend_from_slice(&1_u16.to_be_bytes()); // num_bootstrap_methods
    class.extend_from_slice(&10_u16.to_be_bytes()); // MethodHandle #10
    class.extend_from_slice(&bootstrap_args.to_be_bytes());
    for _ in 0..bootstrap_args {
        class.extend_from_slice(&13_u16.to_be_bytes());
    }
    class
}

#[test]
fn constant_value_fields_intern_large_dynamic_constant_via_rc() {
    // Verify Reader::constant interns the decoded CONSTANT_Dynamic into one Rc<[u16]>.
    // 10 * 60,000 = ~600,000 UTF-16 units (~1.2 MB).
    let class = build_many_constant_value_fields_class(u16::MAX, 0x0001, 10);
    let reader = Reader::new(&class).expect("valid class");
    let first = reader.constant(14).expect("dynamic").expect("non-null");
    let second = reader.constant(14).expect("dynamic").expect("non-null");
    assert!(Rc::ptr_eq(&first, &second));
    assert!(first.len() > 600_000);

    // 65,535 distinct ConstantValue fields referencing the single ~1.2 MB CONSTANT_Dynamic
    // share that Rc<[u16]> instead of cloning ~78 GB.
    let mut metadata = Metadata::new();
    let options = Options {
        write_limit: None,
        charsets: &JdkCharsets,
    };
    let out = parse_class(&class, "application/java-vm", &mut metadata, options)
        .expect("65,535 ConstantValue fields complete with bounded memory");
    assert!(out.to_string_lossy().contains("public Object f;"));

    // Verify exact formatted ConstantValue output for a static final field.
    let single_static = build_many_constant_value_fields_class(1, 0x0018, 1);
    let mut metadata = Metadata::new();
    let out = parse_class(
        &single_static,
        "application/java-vm",
        &mut metadata,
        options,
    )
    .expect("static final ConstantValue formats cleanly");
    let text = out.to_string_lossy();
    assert!(text.contains("static final Object f = f : Ljava/lang/Object;"));
}

#[test]
fn interleaved_source_debug_extension_and_deprecated_jumps_halt_within_budget() {
    let pairs = 2_000_usize;
    let payload_len = 1_000_000_usize;
    let mut class = Vec::new();
    class.extend_from_slice(&0xCAFE_BABE_u32.to_be_bytes());
    class.extend_from_slice(&0_u16.to_be_bytes());
    class.extend_from_slice(&55_u16.to_be_bytes());
    class.extend_from_slice(&7_u16.to_be_bytes()); // cp_count
    push_utf8(&mut class, "DebugBomb"); // #1
    class.extend_from_slice(&[7, 0, 1]); // #2 Class(#1)
    push_utf8(&mut class, "java/lang/Object"); // #3
    class.extend_from_slice(&[7, 0, 3]); // #4 Class(#3)
    push_utf8(&mut class, "SourceDebugExtension"); // #5
    push_utf8(&mut class, "Deprecated"); // #6
    class.extend_from_slice(&0x0021_u16.to_be_bytes());
    class.extend_from_slice(&2_u16.to_be_bytes());
    class.extend_from_slice(&4_u16.to_be_bytes());
    class.extend_from_slice(&0_u16.to_be_bytes()); // interfaces
    class.extend_from_slice(&0_u16.to_be_bytes()); // fields
    class.extend_from_slice(&0_u16.to_be_bytes()); // methods
    class.extend_from_slice(&((pairs * 2) as u16).to_be_bytes()); // class attributes_count

    let forward_len = (pairs * 6 + payload_len - 6) as i32;
    let backward_len = -((pairs * 6 + payload_len) as i32);
    assert!(pairs * usize::try_from(forward_len).unwrap() > 2_000_000_000);
    for _ in 0..pairs {
        class.extend_from_slice(&5_u16.to_be_bytes()); // SourceDebugExtension
        class.extend_from_slice(&forward_len.to_be_bytes());
    }
    class.resize(class.len() + payload_len, b'A');
    for _ in 0..pairs {
        class.extend_from_slice(&6_u16.to_be_bytes()); // Deprecated
        class.extend_from_slice(&backward_len.to_be_bytes());
    }

    let mut metadata = Metadata::new();
    let options = Options {
        write_limit: None,
        charsets: &JdkCharsets,
    };
    let err = parse_class(&class, "application/java-vm", &mut metadata, options).unwrap_err();
    assert!(
        matches!(
            err,
            ExtractionError::Undecidable {
                cause: Undecidable::Hang,
                ..
            }
        ),
        "expected Undecidable::Hang, got {err:?}"
    );
}

fn build_method_handle_fields_class(handle_count: u16, field_access: u16) -> Vec<u8> {
    let huge = "H".repeat(60_000);
    let mut class = Vec::new();
    class.extend_from_slice(&0xCAFE_BABE_u32.to_be_bytes());
    class.extend_from_slice(&0_u16.to_be_bytes());
    class.extend_from_slice(&55_u16.to_be_bytes());
    let cp_count = 12 + handle_count;
    class.extend_from_slice(&cp_count.to_be_bytes());
    push_utf8(&mut class, "HandleBomb"); // #1
    class.extend_from_slice(&[7, 0, 1]); // #2 Class(#1)
    push_utf8(&mut class, "java/lang/Object"); // #3
    class.extend_from_slice(&[7, 0, 3]); // #4 Class(#3)
    push_utf8(&mut class, "ConstantValue"); // #5
    push_utf8(&mut class, "f"); // #6
    push_utf8(&mut class, "I"); // #7
    push_utf8(&mut class, &huge); // #8
    class.extend_from_slice(&[7, 0, 8]); // #9 Class(#8)
    class.extend_from_slice(&[12, 0, 8, 0, 8]); // #10 NameAndType(#8, #8)
    class.extend_from_slice(&[10, 0, 9, 0, 10]); // #11 Methodref(#9, #10)
    for _ in 0..handle_count {
        class.extend_from_slice(&[15, 6, 0, 11]); // #12.. MethodHandle(6, #11)
    }
    class.extend_from_slice(&0x0021_u16.to_be_bytes());
    class.extend_from_slice(&2_u16.to_be_bytes());
    class.extend_from_slice(&4_u16.to_be_bytes());
    class.extend_from_slice(&0_u16.to_be_bytes()); // interfaces
    let field_count = if handle_count == 1 {
        u16::MAX
    } else {
        handle_count
    };
    class.extend_from_slice(&field_count.to_be_bytes());
    for idx in 0..field_count {
        let handle_idx = if handle_count == 1 { 12 } else { 12 + idx };
        class.extend_from_slice(&field_access.to_be_bytes());
        class.extend_from_slice(&6_u16.to_be_bytes()); // name "f"
        class.extend_from_slice(&7_u16.to_be_bytes()); // descriptor "I"
        class.extend_from_slice(&1_u16.to_be_bytes()); // attributes_count
        class.extend_from_slice(&5_u16.to_be_bytes()); // ConstantValue
        class.extend_from_slice(&2_u32.to_be_bytes());
        class.extend_from_slice(&handle_idx.to_be_bytes());
    }
    class.extend_from_slice(&0_u16.to_be_bytes()); // methods
    class.extend_from_slice(&0_u16.to_be_bytes()); // class attrs
    class
}

#[test]
fn non_static_fields_intern_and_drop_large_method_handle_constant() {
    // 1. 65,535 non-static fields referencing one ~180K-unit CONSTANT_MethodHandle:
    //    Reader::constant interns it via Rc, and read_member drops non-static values.
    let class = build_method_handle_fields_class(1, 0x0001);
    let reader = Reader::new(&class).expect("valid class");
    let first = reader.constant(12).expect("handle").expect("non-null");
    let second = reader.constant(12).expect("handle").expect("non-null");
    assert!(Rc::ptr_eq(&first, &second));
    assert!(first.len() >= 180_000);

    let mut metadata = Metadata::new();
    let options = Options {
        write_limit: None,
        charsets: &JdkCharsets,
    };
    let out = parse_class(&class, "application/java-vm", &mut metadata, options)
        .expect("65,535 non-static MethodHandle fields complete cleanly");
    assert!(out.to_string_lossy().contains("public int f;"));

    // 2. 300 distinct CONSTANT_MethodHandle entries (~180K units each = 54M units > 32M limit)
    //    halt cleanly with Undecidable::Heap instead of allocating gigabytes.
    let distinct = build_method_handle_fields_class(300, 0x0001);
    let mut metadata = Metadata::new();
    let err = parse_class(&distinct, "application/java-vm", &mut metadata, options).unwrap_err();
    assert!(
        matches!(
            err,
            ExtractionError::Undecidable {
                cause: Undecidable::Heap,
                ..
            }
        ),
        "expected Undecidable::Heap, got {err:?}"
    );
}
