use super::*;

fn word(text: &str) -> Vec<u32> {
    text.chars().map(u32::from).collect()
}

fn string(text: &str) -> Dfa {
    Dfa::string(&word(text)).expect("small")
}

#[test]
fn concatenation_union_and_repetition_accept_their_languages() {
    let ab =
        Dfa::concatenate(&[string("a"), Dfa::char_range(u32::from('b'), u32::from('c'))]).unwrap();
    assert!(ab.accepts(&word("ab")) && ab.accepts(&word("ac")) && !ab.accepts(&word("a")));
    let either = Dfa::union(&[string("x"), ab.clone()]).unwrap();
    assert!(
        either.accepts(&word("x")) && either.accepts(&word("ac")) && !either.accepts(&word("xa"))
    );
    let star = ab.repeat().unwrap();
    assert!(star.accepts(&[]) && star.accepts(&word("abac")) && !star.accepts(&word("aba")));
    let between = string("a").repeat_between(1, 3).unwrap();
    assert!(
        !between.accepts(&[]) && between.accepts(&word("aaa")) && !between.accepts(&word("aaaa"))
    );
    assert!(string("a").repeat_between(2, 1).unwrap().is_empty());
    let at_least = string("a").repeat_at_least(2).unwrap();
    assert!(!at_least.accepts(&word("a")) && at_least.accepts(&word("aaaaa")));
}

#[test]
fn complement_and_intersection_range_over_every_code_point() {
    let not_a = string("a").complement().unwrap();
    assert!(not_a.accepts(&[]) && not_a.accepts(&[0xD800]) && !not_a.accepts(&word("a")));
    assert!(not_a.accepts(&[MAX_CODE_POINT, 0]));
    let both = Dfa::any_string().intersection(&not_a).unwrap();
    assert_eq!(both, not_a);
    assert!(Dfa::any_string().complement().unwrap().is_empty());
}

#[test]
fn minimal_automata_reveal_a_prefix_followed_by_anything() {
    let prefixed = Dfa::concatenate(&[string("ab"), Dfa::any_string()]).unwrap();
    assert_eq!(
        prefixed.common_prefix(),
        (word("ab"), PrefixForm::PrefixThenAnything)
    );
    assert_eq!(
        Dfa::any_string().common_prefix(),
        (Vec::new(), PrefixForm::PrefixThenAnything)
    );
    let longer = Dfa::concatenate(&[
        string("ab"),
        Dfa::char_range(0, MAX_CODE_POINT),
        Dfa::any_string(),
    ])
    .unwrap();
    assert_eq!(longer.common_prefix(), (word("ab"), PrefixForm::Other));
    assert_eq!(
        string("abc").common_prefix(),
        (word("abc"), PrefixForm::Other)
    );
}

#[test]
fn term_bytes_decode_as_lucene_encodes_code_points() {
    assert_eq!(
        decode_code_points(b"a\xed\xa0\x80"),
        Some(vec![0x61, 0xD800])
    );
    assert_eq!(
        decode_code_points("\u{1d538}".as_bytes()),
        Some(vec![0x1_D538])
    );
    assert_eq!(decode_code_points(b"\xc0\x80"), None);
    assert_eq!(decode_code_points(b"\xf4\x90\x80\x80"), None);
    assert_eq!(decode_code_points(b"ab\xc3"), None);
    assert_eq!(decode_code_points(b"\xff"), None);
    assert_eq!(java_utf8(&[0x61, 0xDFFF]), b"a\xef\xbf\xbd");
}

#[test]
fn surrogates_encode_in_three_bytes() {
    assert_eq!(
        encode_code_points(&[0x61, 0xD800, 0x1_D538]),
        b"a\xed\xa0\x80\xf0\x9d\x94\xb8"
    );
    assert_eq!(
        encode_code_points(&[0xE9, 0x800]),
        "\u{e9}\u{800}".as_bytes()
    );
}

#[test]
fn construction_past_the_state_budget_is_refused() {
    let long = vec![u32::from('a'); MAX_STATES];
    assert_eq!(Dfa::string(&long), Err(TooComplex));
    assert_eq!(string("ab").repeat_between(0, MAX_STATES), Err(TooComplex));
}

#[test]
fn repetition_past_the_transition_budget_is_refused() {
    // 2 states, 50 disjoint transitions -> 49,999 copies stay below MAX_STATES
    // (99,998 < 100,000) but exceed MAX_TRANSITIONS (2,499,950 > 1,000,000).
    let disjoint: Vec<Transition> = (0..50u32)
        .map(|i| Transition {
            min: 0x0100 + 2 * i,
            max: 0x0100 + 2 * i,
            to: 1,
        })
        .collect();
    let wide_class = Dfa {
        states: vec![
            DfaState {
                accept: false,
                transitions: disjoint,
            },
            DfaState {
                accept: true,
                transitions: Vec::new(),
            },
        ],
        initial: 0,
    };
    assert_eq!(wide_class.repeat_between(49_999, 49_999), Err(TooComplex));
    assert_eq!(wide_class.repeat_at_least(49_998), Err(TooComplex));
}

#[test]
fn nfa_and_dfa_operations_past_the_transition_budget_are_refused() {
    // Nfa::add_transition refuses past MAX_TRANSITIONS.
    let mut nfa = Nfa::default();
    let s0 = nfa.add_state(false).unwrap();
    let s1 = nfa.add_state(true).unwrap();
    for i in 0..MAX_TRANSITIONS {
        let cp = u32::try_from(i % 0x10_0000).unwrap();
        nfa.add_transition(s0, cp, cp, s1).unwrap();
    }
    assert_eq!(nfa.add_transition(s0, 0, 0, s1), Err(TooComplex));

    // Nfa::embed refuses cumulative transitions past MAX_TRANSITIONS.
    let large_transitions: Vec<Transition> = (0..10_000u32)
        .map(|i| Transition {
            min: 2 * i,
            max: 2 * i,
            to: 1,
        })
        .collect();
    let ten_k = Dfa {
        states: vec![
            DfaState {
                accept: false,
                transitions: large_transitions,
            },
            DfaState {
                accept: true,
                transitions: Vec::new(),
            },
        ],
        initial: 0,
    };
    let mut embed_nfa = Nfa::default();
    for _ in 0..100 {
        embed_nfa.embed(&ten_k).unwrap();
    }
    assert_eq!(embed_nfa.embed(&ten_k), Err(TooComplex));

    // Nfa::determinize refuses when subset construction exceeds MAX_TRANSITIONS
    // even when both NFA transitions and DFA state count stay small.
    let mut det_nfa = Nfa::default();
    let d0 = det_nfa.add_state(false).unwrap();
    let mut branches = Vec::new();
    for _ in 0..8 {
        branches.push(det_nfa.add_state(true).unwrap());
    }
    for k in 0..10_000u32 {
        det_nfa.add_transition(d0, 2 * k, 2 * k, d0).unwrap();
    }
    for (idx, &branch) in branches.iter().enumerate() {
        let cp = u32::try_from(2 * idx).unwrap();
        det_nfa.add_transition(d0, cp, cp, branch).unwrap();
        det_nfa.add_transition(branch, 0, 20_000, branch).unwrap();
    }
    assert_eq!(det_nfa.determinize(d0), Err(TooComplex));

    // Dfa::totalized / complement refuses when filling gaps exceeds MAX_TRANSITIONS.
    let many_states: Vec<DfaState> = (0..50_000)
        .map(|i| DfaState {
            accept: i == 49_999,
            transitions: (0..15u32)
                .map(|j| Transition {
                    min: 1 + 2 * j,
                    max: 1 + 2 * j,
                    to: (i + 1).min(49_999),
                })
                .collect(),
        })
        .collect();
    let dense = Dfa {
        states: many_states,
        initial: 0,
    };
    assert_eq!(dense.complement(), Err(TooComplex));

    // Dfa::intersection refuses when product transitions exceed MAX_TRANSITIONS.
    let left_chain: Vec<DfaState> = (0..1_100)
        .map(|i| DfaState {
            accept: i == 1_099,
            transitions: (0..1_000u32)
                .map(|j| Transition {
                    min: j,
                    max: j,
                    to: (i + 1).min(1_099),
                })
                .collect(),
        })
        .collect();
    let right_chain = Dfa::any_string();
    let big_left = Dfa {
        states: left_chain,
        initial: 0,
    };
    assert_eq!(big_left.intersection(&right_chain), Err(TooComplex));
}

#[test]
fn intersection_with_many_disjoint_transitions_runs_in_linear_time() {
    let count = 32_000u32;
    let left_transitions: Vec<Transition> = (0..count)
        .map(|k| Transition {
            min: 3 * k,
            max: 3 * k + 1,
            to: if k % 2 == 0 { 1 } else { 2 },
        })
        .collect();
    let right_transitions: Vec<Transition> = (0..count)
        .map(|m| Transition {
            min: 4 * m + 1,
            max: 4 * m + 2,
            to: 1,
        })
        .collect();

    let left = Dfa {
        states: vec![
            DfaState {
                accept: false,
                transitions: left_transitions,
            },
            DfaState {
                accept: true,
                transitions: vec![Transition {
                    min: u32::from('a'),
                    max: u32::from('a'),
                    to: 3,
                }],
            },
            DfaState {
                accept: true,
                transitions: vec![Transition {
                    min: u32::from('b'),
                    max: u32::from('b'),
                    to: 3,
                }],
            },
            DfaState {
                accept: true,
                transitions: Vec::new(),
            },
        ],
        initial: 0,
    };
    let right = Dfa {
        states: vec![
            DfaState {
                accept: false,
                transitions: right_transitions,
            },
            DfaState {
                accept: true,
                transitions: vec![Transition {
                    min: u32::from('a'),
                    max: u32::from('b'),
                    to: 2,
                }],
            },
            DfaState {
                accept: true,
                transitions: Vec::new(),
            },
        ],
        initial: 0,
    };

    let both = left.intersection(&right).expect("intersects cleanly");
    assert!(!both.accepts(&[]));
    let suffix_a = u32::from('a');
    let suffix_b = u32::from('b');
    let suffix_c = u32::from('c');
    for cp in 0..=(4 * count + 4) {
        assert_eq!(
            both.accepts(&[cp]),
            left.accepts(&[cp]) && right.accepts(&[cp]),
            "mismatch at single code point {cp}"
        );
        assert_eq!(
            both.accepts(&[cp, suffix_a]),
            left.accepts(&[cp, suffix_a]) && right.accepts(&[cp, suffix_a]),
            "mismatch at [{cp}, 'a']"
        );
        assert_eq!(
            both.accepts(&[cp, suffix_b]),
            left.accepts(&[cp, suffix_b]) && right.accepts(&[cp, suffix_b]),
            "mismatch at [{cp}, 'b']"
        );
        assert_eq!(
            both.accepts(&[cp, suffix_c]),
            left.accepts(&[cp, suffix_c]) && right.accepts(&[cp, suffix_c]),
            "mismatch at [{cp}, 'c']"
        );
    }
}

#[test]
fn nfa_add_epsilon_refuses_past_epsilon_budget() {
    let mut nfa = Nfa::default();
    let s0 = nfa.add_state(false).unwrap();
    let s1 = nfa.add_state(true).unwrap();
    for _ in 0..MAX_EPSILONS {
        nfa.add_epsilon(s0, s1).unwrap();
    }
    assert_eq!(nfa.add_epsilon(s0, s1), Err(TooComplex));
}

#[test]
fn determinize_refuses_optional_repetition_at_its_work_budgets() {
    use super::super::regexp::{RegexpError, parse};

    fn measure<T>(operation: impl FnOnce() -> T) -> (T, DeterminizeWork) {
        LAST_DETERMINIZE_WORK.set(DeterminizeWork::default());
        let result = operation();
        (result, LAST_DETERMINIZE_WORK.get())
    }

    // The final attempted charge can count an entire subset at once and
    // exceed the limit by at most the number of NFA states.
    // (0?){0,49999}
    let opt_zero = string("0").optional().unwrap();
    let (result, zero_work) = measure(|| opt_zero.repeat_between(0, 49_999));
    assert_eq!(result, Err(TooComplex));
    assert!(
        zero_work.visits <= MAX_DETERMINIZE_VISITS
            && (MAX_DETERMINIZE_SUBSET_STATES + 1..=MAX_DETERMINIZE_SUBSET_STATES + MAX_STATES)
                .contains(&zero_work.subset_states),
        "expected the subset budget to stop optional zero repetition, got {zero_work:?}"
    );

    let units_zero: Vec<u16> = "(0?){0,49999}".encode_utf16().collect();
    let (result, regexp_work) = measure(|| parse(&units_zero).unwrap().to_automaton());
    assert_eq!(result, Err(RegexpError::TooComplex));
    assert_eq!(regexp_work, zero_work);

    // ((a|c|e|g|i|k|m|o|q|s)?){0,49999}
    let ten_chars: Vec<Dfa> = ['a', 'c', 'e', 'g', 'i', 'k', 'm', 'o', 'q', 's']
        .into_iter()
        .map(|ch| Dfa::char_range(u32::from(ch), u32::from(ch)))
        .collect();
    let opt_ten = Dfa::union(&ten_chars).unwrap().optional().unwrap();
    let (result, ten_work) = measure(|| opt_ten.repeat_between(0, 49_999));
    assert_eq!(result, Err(TooComplex));
    assert!(
        ten_work.subset_states <= MAX_DETERMINIZE_SUBSET_STATES
            && (MAX_DETERMINIZE_VISITS + 1..=MAX_DETERMINIZE_VISITS + MAX_STATES)
                .contains(&ten_work.visits),
        "expected the visit budget to stop optional character repetition, got {ten_work:?}"
    );

    let units_ten: Vec<u16> = "((a|c|e|g|i|k|m|o|q|s)?){0,49999}".encode_utf16().collect();
    let (result, regexp_work) = measure(|| parse(&units_ten).unwrap().to_automaton());
    assert_eq!(result, Err(RegexpError::TooComplex));
    assert_eq!(regexp_work, ten_work);
}
