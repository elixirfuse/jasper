use super::*;

/// `01ARZ3NDEKTSV4RRFFQ69G5FAV`, the worked example from the ULID spec,
/// decomposed with an independent implementation.
const SPEC_TIME: u64 = 1_469_922_850_259;
const SPEC_RAND: [u8; 10] = [0xd6, 0x76, 0x4c, 0x61, 0xef, 0xb9, 0x93, 0x02, 0xbd, 0x5b];
const SPEC_ID: &str = "01ARZ3NDEKTSV4RRFFQ69G5FAV";

#[test]
fn encodes_the_spec_example_and_round_trips_its_timestamp() {
    assert_eq!(encode(SPEC_TIME, &SPEC_RAND), SPEC_ID);
    assert_eq!(timestamp_ms(SPEC_ID), Some(SPEC_TIME));
    assert_eq!(decode(SPEC_ID), Some((SPEC_TIME, SPEC_RAND)));
}

#[test]
fn is_valid_accepts_only_canonical_form() {
    assert!(is_valid(SPEC_ID));
    for bad in [
        "",
        "01ARZ3NDEKTSV4RRFFQ69G5FA",       // short
        "01ARZ3NDEKTSV4RRFFQ69G5FAVX",     // long
        "01arz3ndektsv4rrffq69g5fav",      // lowercase
        "01ARZ3NDEKTSV4RRFFQ69G5FAU",      // U is not Crockford
        "01ARZ3NDEKTSV4RRFFQ69G5FA-",      // punctuation
        "01ARZ3NDEKTSV4RRFFQ69G5F\u{c4}V", // multibyte char
    ] {
        assert!(!is_valid(bad), "{bad:?} must be rejected");
        assert_eq!(timestamp_ms(bad), None);
    }
}

#[test]
fn lexicographic_order_follows_time() {
    let rand = [7u8; 10];
    let earlier = encode(1_000_000, &rand);
    let later = encode(1_000_001, &rand);
    assert_eq!(earlier, "000000YGJ00W3GE1R70W3GE1R7");
    assert_eq!(later, "000000YGJ10W3GE1R70W3GE1R7");
    assert!(earlier < later);
    assert_eq!(later.len(), LEN);
}

#[test]
fn time_component_saturates_rather_than_overflowing() {
    let max = encode((1u64 << 48) - 1, &[0u8; 10]);
    // The first char only has room for the low 3 of its 5 bits.
    assert_eq!(max, "7ZZZZZZZZZ0000000000000000");
    assert_eq!(timestamp_ms(&max), Some((1u64 << 48) - 1));
    assert_eq!(encode(1u64 << 48, &[0u8; 10]), encode(0, &[0u8; 10]));
}

#[test]
fn every_random_bit_reaches_the_output() {
    let zeros = encode(1, &[0u8; 10]);
    assert_eq!(zeros, "00000000010000000000000000");
    assert_eq!(encode(1, &[0xffu8; 10]), "0000000001ZZZZZZZZZZZZZZZZ");
    // Flipping the very last random bit must change the id: no truncation.
    let mut last_bit = [0u8; 10];
    last_bit[9] = 1;
    assert_eq!(encode(1, &last_bit), "00000000010000000000000001");
}

#[test]
fn now_is_strictly_monotonic_within_a_process() {
    let mut previous = String::new();
    for _ in 0..5_000 {
        let id = now().unwrap();
        assert!(is_valid(&id));
        assert!(
            id > previous,
            "ids must strictly increase: {previous} then {id}"
        );
        previous = id;
    }
}

#[test]
fn ids_follow_the_ones_seen_elsewhere_but_not_into_the_far_future() {
    // The remote is ahead of this clock: the next id still comes after it.
    let ahead = encode(now_ms().unwrap() + 3_600_000, &[0xff; 10]);
    observe(&ahead);
    assert!(now().unwrap() > ahead);
    let year_10889 = encode((1u64 << 48) - 1, &[0; 10]);
    let too_far = encode(now_ms().unwrap() + MAX_AHEAD_MS + 60_000, &[0; 10]);
    for id in [year_10889.as_str(), too_far.as_str(), "not an id"] {
        observe(id);
        assert!(now().unwrap() < too_far, "{id}");
    }
    // An old id does not turn anything back.
    let latest = now().unwrap();
    observe(SPEC_ID);
    assert!(now().unwrap() > latest);
}
