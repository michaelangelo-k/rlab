use super::*;
use crate::input::decode;

#[test]
fn exact_decimal_clocks_and_ranks() {
    assert_eq!(duration_ps("0.000000000001s").unwrap(), 1);
    assert_eq!(duration_ps("8.75ms").unwrap(), 8_750_000_000);
    assert_eq!(decimal("1e-9", MS).unwrap(), 1);
    assert_eq!(decimal("0.001e+3", MS).unwrap(), MS);
    assert!(decimal("1e-10", MS).is_err());
    assert!(decimal("1e2147483647", MS).is_err());
    assert_eq!(duration_ps("18446744073709551615ps").unwrap(), u64::MAX);
    for bad in ["0.1ps", "18446744073709551616ps", "-1ms", "inf", "1..2ms"] {
        assert!(duration_ps(bad).is_err());
    }
    assert_eq!(percentile("p99.9999999999"), Some(RANKS - 1));
    assert_eq!(percentile("p100.0000000001"), None);
    let p: Measurement = decode("{p89: 0.000000001}").unwrap();
    assert_eq!(p.anchors(), [(890_000_000_000, 1)]);
}
#[test]
fn anchors_survive_every_interpolation() {
    let p: Measurement = decode("{p89: 8.75, p100: 99, p99.999: 21, p0: 0}").unwrap();
    for mode in [Curve::Linear, Curve::Exponential, Curve::Step] {
        let q = p.compile(DAY, mode).unwrap();
        for (r, t) in p.anchors() {
            assert_eq!(q.quantile(r), t);
        }
        let mut last = 0;
        for i in 0..=10000 {
            let v = q.quantile(i * (RANKS / 10000));
            assert!(v >= last);
            last = v;
        }
        assert_eq!(q.max(), 99 * MS);
    }
    let q = p.compile(DAY, Curve::Linear).unwrap();
    assert_eq!(q.quantile(445_000_000_000), 4_375_000_000);
}
#[test]
fn reject_obsolete_or_inconsistent_measurements() {
    for bad in [
        "15",
        "{}",
        "{p89: 1, p89.0: 2}",
        "{p89: 2, p90: 1}",
        "{p89: -1}",
        "{points: [{percentile: p100, value: 10}]}",
        "{p89: 0.0000000001}",
    ] {
        assert!(decode::<Measurement>(bad).is_err(), "{bad}");
    }
}
