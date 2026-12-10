//! `HashMapOrder` against the image's JDK 21: the orders below are what
//! `new HashMap<String, Object>()` iterates after `put`s of the keys in
//! order (`HM.java`, run with the image's `java`).

use super::HashMapOrder;

/// The iteration order of `keys` put in order.
fn order(keys: &[&str]) -> Vec<String> {
    let mut map = HashMapOrder::default();
    for (index, key) in keys.iter().enumerate() {
        let units: Vec<u16> = key.encode_utf16().collect();
        assert_eq!(map.put(&units, index), None);
    }
    map.order()
        .into_iter()
        .map(|index| keys[index].to_owned())
        .collect()
}

#[test]
fn keys_iterate_in_bucket_order() {
    assert_eq!(
        order(&["width", "height", "duration", "framerate", "a", "b"]),
        ["duration", "a", "b", "framerate", "width", "height"]
    );
}

#[test]
fn an_equal_key_replaces_in_place() {
    let mut map = HashMapOrder::default();
    let key: Vec<u16> = "k".encode_utf16().collect();
    assert_eq!(map.put(&key, 0), None);
    assert_eq!(map.put(&key, 1), Some(0));
    assert_eq!(map.order(), [0]);
}

#[test]
fn resizes_keep_java_order() {
    let keys: Vec<String> = (0..40).map(|i| format!("k{}", i * 7919 % 1000)).collect();
    let keys: Vec<&str> = keys.iter().map(String::as_str).collect();
    let java = "k947, k408, k704, k190, k56, k380, k165, k461, k785, k246, k542, k489, k841, \
                k866, k327, k623, k109, k922, k838, k0, k84, k919, k3, k271, k28, k570, k352, \
                k299, k651, k595, k433, k894, k732, k676, k137, k514, k975, k813, k757, k218";
    assert_eq!(order(&keys).join(", "), java);
}

/// Checks one case: `keys` and the image's order, comma-separated.
fn check(keys: &str, java: &str) {
    let keys: Vec<&str> = keys.split(',').collect();
    assert_eq!(order(&keys).join(","), java);
}

/// Keys sharing the low 8 hash bits: two resizes, then a tree that later `put`s grow.
#[test]
fn tree_bins_c1() {
    check(
        "a1velu,a45og5,a6hrx0,a2rqdo,a7buc6,a8yu0q,a7q5i5,awe1k,a2g3d8,a8sy2k,a63e09,a6ckfs,\
        a8gea8,a29lst",
        "a6hrx0,a1velu,a29lst,a45og5,a2rqdo,a7buc6,a8yu0q,a7q5i5,awe1k,a2g3d8,a8sy2k,a8gea8,\
        a63e09,a6ckfs",
    );
}

/// Two trees' worth of keys either side of bit 6, split by a resize and both treeified again.
#[test]
fn tree_bins_c2() {
    check(
        "b2w09g,c8oxec,b3s2ju,c26kze,b24aqe,cjnx2,b4e5t5,c7zsrz,b28yn0,c2z5jm,b3qutz,c3pb7l,\
        b5t1bp,c79f3i,b32g9w,c9l843,b98qe1,cvemj,b9441m,c6trzc,f0,f1,f2,f3,f4,f5,f6,f7,f8,f9,\
        f10,f11,f12,f13,f14,f15,f16,f17,f18,f19,f20,f21,f22,f23,f24,f25,f26,f27,f28,f29,f30,\
        f32,f33,f34,f35,f36,f37,f38,f39,f40,f41,f42,f43,f44,f45,f46,f47,f48,f49,f50,d36k2v,\
        d17rfr,d4n1ec,d36ycy",
        "f50,f10,b4e5t5,b2w09g,b32g9w,b3s2ju,b24aqe,b5t1bp,b98qe1,d36k2v,d36ycy,d4n1ec,d17rfr,\
        b9441m,b28yn0,b3qutz,f12,f11,f14,f13,f0,f16,f1,f15,f2,f18,f3,f17,f4,f5,f19,f6,f7,f8,\
        f9,f21,f20,f23,f22,f25,f24,f27,f26,f29,f28,f30,f32,c8oxec,c26kze,cjnx2,cvemj,c9l843,\
        c7zsrz,c79f3i,c6trzc,c2z5jm,c3pb7l,f34,f33,f36,f35,f38,f37,f39,f41,f40,f43,f42,f45,\
        f44,f47,f46,f49,f48",
    );
}

/// A tree split into a tree and an untreeified list, which then grows into a tree again.
#[test]
fn tree_bins_c3() {
    check(
        "e2njup,e2748h,e3k6a8,e5fq6x,e27d47,e97ob4,e5ni3f,e9g6fh,e36891,gqgmy,g73cm8,g75pkj,\
        h0,h2,h3,h4,h5,h6,h7,h8,h9,h10,h12,h13,h14,h15,h16,h17,h18,h19,h20,h21,h22,h23,h24,\
        h25,h26,h27,h28,h29,h30,h31,h32,h34,h35,h36,h37,h38,h39,h40,h41,h42,h43,h44,h45,h46,\
        h47,h48,h49,h50,i3s32a,i4hofg,i5evrc,i8trbf,i2thdq,i5fael,i4ogar",
        "h50,h10,h12,e2njup,e5fq6x,e2748h,e3k6a8,e27d47,e97ob4,e5ni3f,e9g6fh,e36891,h14,h13,\
        h16,h15,h18,h17,h19,h21,h20,h23,h22,h25,h24,h27,h26,h29,h28,h30,h32,h31,h0,h34,\
        i4hofg,gqgmy,g75pkj,g73cm8,i3s32a,i5evrc,i8trbf,i2thdq,i5fael,i4ogar,h2,h36,h3,h35,\
        h4,h38,h5,h37,h6,h7,h39,h8,h9,h41,h40,h43,h42,h45,h44,h47,h46,h49,h48",
    );
}

/// Equal hash codes: the tree orders them by `String.compareTo`.
#[test]
fn tree_bins_c4() {
    check(
        "BBAaAaAa,AaBBAaBB,BBAaAaBB,BBAaBBAa,AaBBBBBB,AaBBAaAa,BBAaBBBB,BBBBAaBB,BBBBBBBB,\
        BBBBBBAa,AaAaBBBB,BBBBAaAa,AaBBBBAa,AaAaAaBB,AaAaBBAa,AaAaAaAa,z0,z1,z2,z3,z4,z5,z6,\
        z7,z8,z9,z10,z11,z12,z13,z14,z15,z16,z17,z18,z19,z20,z21,z22,z23,z24,z25,z26,z27,z28,\
        z29,z30,z31,z32,z33,z34,z35,z36,z37,z38,z39,z40,z41,z42,z43,z44,z45,z46,z47,z48,z49,\
        z50,z51,z52,z53,z54,z55,z56,z57,z58,z59",
        "z50,z52,z51,z10,z54,z53,z12,z56,z11,z55,z14,z58,z13,z57,z16,z15,z59,z18,z17,z19,z21,\
        z20,z23,z22,z25,z24,z27,z26,z29,z28,BBAaBBAa,BBAaAaAa,AaBBAaBB,BBAaAaBB,AaBBBBBB,\
        AaBBBBAa,AaBBAaAa,BBAaBBBB,BBBBAaAa,BBBBAaBB,BBBBBBBB,BBBBBBAa,AaAaBBBB,AaAaAaBB,\
        AaAaAaAa,AaAaBBAa,z30,z32,z31,z34,z33,z36,z35,z38,z37,z39,z0,z41,z1,z40,z2,z43,z3,\
        z42,z4,z45,z5,z44,z6,z47,z7,z46,z8,z49,z9,z48",
    );
}
