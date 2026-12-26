use super::*;

fn measured(text: &str) -> Measurement {
    serde_yaml_ng::from_str(text).unwrap()
}

#[test]
fn deadlines_and_controls_cover_every_rank() {
    let source = measured("{p50: 10, p90: 15, p99: 50, p99.9: 100}");
    assert_eq!(source.boundary, Boundary::Server);
    assert_eq!(source.interpolation, None);
    assert_eq!(source.timeout_bounds(40), (10_000, 100_000));
    // Solve L(p) <= 39 by hand, since rounding up to 40 already expires.
    // The exponential count is ceil(100000 * 10^(-24/35)).
    for (curve, p95, timeouts) in [
        (Curve::Exponential, 26, 20_620),
        (Curve::Power, 22, 16_084),
        (Curve::Linear, 35, 38_286),
        (Curve::Step, 50, 100_000),
    ] {
        let distribution = source.compile(250, curve).unwrap();
        assert_eq!(distribution.quantile(950_000), p95);
        assert_eq!(distribution.quantile(0), 0);
        assert_eq!(distribution.sample(u64::MAX), 250);
        for (rank, value) in source.anchors() {
            assert_eq!(distribution.quantile(rank), value);
        }
        let mut count = 0;
        let mut last = 0;
        for rank in 1..=MILLION {
            let time = distribution.quantile(rank);
            assert!(time >= last);
            count += u64::from(time >= 40);
            last = time;
        }
        assert_eq!(count, timeouts);
    }
}

#[test]
fn explicit_curve_and_bounds_override_defaults() {
    let source = measured(
        "boundary: client
interpolation: step
points:
  - {percentile: p100, value: 100}
  - {percentile: p0, value: 2}
  - {percentile: p50, value: 10}",
    );
    assert_eq!(source.boundary, Boundary::Client);
    assert_eq!(source.anchors(), [(500_000, 10), (MILLION, 100)]);
    let d = source.compile(150, Curve::Exponential).unwrap();
    assert_eq!((d.min(), d.max()), (2, 100));
    assert_eq!(d.quantile(1), 10);
    assert_eq!(d.quantile(500_001), 100);
    assert_eq!(source.timeout_bounds(2), (MILLION, MILLION));
    assert_eq!(source.timeout_bounds(101), (0, 0));
    assert!(source.compile(99, Curve::Power).is_err());
    let direct = measured("{p50: 1, p75: 2, boundary: handler, interpolation: linear}");
    assert_eq!(direct.boundary, Boundary::Handler);
    assert_eq!(
        direct.compile(12, Curve::Step).unwrap().quantile(875_000),
        7
    );
}

#[test]
fn fixed_and_histogram_have_exact_deadline_mass() {
    let fixed = measured("0");
    assert_eq!(fixed.timeout_bounds(0), (MILLION, MILLION));
    assert_eq!(fixed.timeout_bounds(1), (0, 0));
    assert!(fixed.compile(1, Curve::Power).unwrap().is_fixed());
    let source = measured(
        "{histogram: [{value: 25, count: 40}, {value: 10, count: 950}, {value: 50, count: 10}]}",
    );
    assert_eq!(
        source.anchors(),
        [(950_000, 10), (990_000, 25), (MILLION, 50)]
    );
    assert_eq!(source.timeout_bounds(25), (50_000, 50_000));
    let d = source.compile(50, Curve::Linear).unwrap();
    assert_eq!(d.quantile(950_000), 10);
    assert_eq!(d.quantile(950_001), 25);
    let extreme = measured(
        "{histogram: [{value: 0, count: 18446744073709551615}, {value: 1, count: 18446744073709551615}]}",
    );
    assert_eq!(extreme.timeout_bounds(1), (500_000, 500_000));
}

#[test]
fn malformed_or_ambiguous_measurements_are_rejected() {
    for s in [
        "-1",
        "86400001",
        "[]",
        "{}",
        "{points: []}",
        "{p0: 1}",
        "{p50: 9, p50.00: 12}",
        "{p99: 1, p50: 2}",
        "{p90: -10}",
        "{p50: 5, p100.1: 9}",
        "{p99.99999: 10}",
        "{points: [[p50, 2]]}",
        "{p50: 1, points: [{percentile: p80, value: 2}]}",
        "{p50: 1, interpolation: normal}",
        "{p50: 1, boundary: backend}",
        "{histogram: [{value: 1, count: 1}], interpolation: step}",
        "{histogram: [{value: 5, count: 20}, {value: 5, count: 2}]}",
        "{histogram: [{value: 5, count: 0}]}",
        "{histogram: [{value: 1, count: 1}, {value: 5, count: 1000000}]}",
        "{histogram: []}",
        "{histogram: [[5,10]]}",
    ] {
        assert!(serde_yaml_ng::from_str::<Measurement>(s).is_err(), "{s}");
    }
    for points in [
        vec![],
        vec![(0, 1), (MILLION, 10)],
        vec![(1, 2), (MILLION, 1)],
        vec![(MILLION, DAY + 1)],
        vec![(1, 2)],
        vec![(MILLION, 1), (MILLION, 2)],
    ] {
        assert!(Distribution::from_points(points).is_err());
    }
}

#[test]
fn adjacent_tail_ranks_and_extreme_durations_are_bounded() {
    let source = measured("{p0: 0, p0.0001: 1, p99.9998: 86399998, p99.9999: 86399999}");
    for curve in [Curve::Exponential, Curve::Power] {
        let d = source.compile(DAY, curve).unwrap();
        assert_eq!(d.sample(0), 1);
        assert_eq!(d.quantile(999_999), DAY - 1);
        assert_eq!(d.quantile(MILLION), DAY);
        assert!((1..DAY - 1).contains(&d.quantile(500_000)));
    }
}

#[test]
fn histogram_bounds_round_outward_and_keep_curve_selection_explicit() {
    let source = measured("{histogram: [{value: 1, count: 1}, {value: 2, count: 2}]}");
    assert_eq!(source.timeout_bounds(2), (666_666, 666_667));
    assert!(source.is_empirical());
    assert!(!source.needs_curve());
    assert!(measured("{p50: 2}").needs_curve());
    assert!(!measured("{p50: 2, interpolation: power}").needs_curve());
}

#[test]
fn narrow_percentile_intervals_preserve_curvature_at_extreme_durations() {
    let source = measured("{p0: 0, p0.01: 86400000}");
    let d = source.compile(DAY, Curve::Exponential).unwrap();
    // ceil(86400000 * log(1/0.99995) / log(1/0.9999))
    assert_eq!(d.quantile(50), 43_198_920);
}
