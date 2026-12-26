mod support;

use serde_json::Value;
use std::process::Command;
use support::invoke;

struct Example {
    scene: &'static str,
    traffic: &'static str,
    rules: &'static str,
}

macro_rules! example {
    ($name:literal) => {
        Example {
            scene: include_str!(concat!("../examples/", $name, "/scene.yaml")),
            traffic: include_str!(concat!("../examples/", $name, "/scenarios.yaml")),
            rules: include_str!(concat!("../examples/", $name, "/invariants.yaml")),
        }
    };
}

impl Example {
    fn run(&self, scene: &str, args: &[&str], code: i32) -> Value {
        let report = invoke(scene, self.traffic, self.rules, args, code);
        assert!(report["insufficient"].as_array().unwrap().is_empty());
        report
    }

    fn edit(&self, before: &str, after: &str) -> String {
        assert_eq!(self.scene.matches(before).count(), 1);
        self.scene.replace(before, after)
    }
}

fn named<'a>(
    list: &'a mut serde_yaml_ng::Value,
    key: &str,
    name: &str,
) -> &'a mut serde_yaml_ng::Value {
    list.as_sequence_mut()
        .unwrap()
        .iter_mut()
        .find(|row| row[key] == name)
        .unwrap()
}

// Keep the full graph and shorten the surge so we can isolate several
// changes at the same peak rate without repeating three minutes each time.
fn short_control(app: &Example) -> String {
    let mut load: serde_yaml_ng::Value = serde_yaml_ng::from_str(app.traffic).unwrap();
    let dinner = named(&mut load["scenarios"], "name", "dinner");
    dinner["duration"] = "8s".into();
    dinner["events"][0]["at"] = "3s".into();
    dinner["events"][0]["duration"] = "2s".into();
    let streams = dinner["workload"].as_sequence_mut().unwrap();
    streams.truncate(8);
    streams[1]["start"] = "2s".into();
    streams[1]["duration"] = "4s".into();
    for (w, rate) in streams
        .iter_mut()
        .zip([1000, 1000, 1000, 1000, 4000, 2000, 5000, 1000])
    {
        w["rps"] = rate.into();
    }
    serde_yaml_ng::to_string(&load).unwrap()
}

fn fifth_proxy(app: &Example) -> String {
    app.edit(
        "name: maps_proxy\n    replicas: 4",
        "name: maps_proxy\n    replicas: 5",
    )
}

#[test]
#[cfg_attr(
    debug_assertions,
    ignore = "multi-million operation example, run with --release"
)]
fn an_extra_restaurant_changes_which_customers_can_get_a_route() {
    let app = example!("dinner-rush");
    let scene = app.scene;
    let traffic = short_control(&app);
    let eight = traffic.replace("count: 9", "count: 8");
    let normal = traffic.replace("extra_ms: 12", "latency_multiplier: 1");
    let longer = app.edit("timeout_ms: 32\n", "timeout_ms: 120\n");
    let fifth = fifth_proxy(&app);

    // At peak, 2,000 pages/s each request one route per restaurant.
    // Checkout and couriers add 1,000 each. During the slowdown each
    // admitted route needs 20 ms, so demand rises from 360 to 400
    // simultaneous workers. Four proxies supply 384. Five supply 480.
    for (scene, workload, cards, victim) in [
        (scene, eight.as_str(), 8, None),
        (scene, normal.as_str(), 9, None),
        (scene, traffic.as_str(), 9, Some("edge.quote")),
        (
            longer.as_str(),
            traffic.as_str(),
            9,
            Some("courier_gateway.directions"),
        ),
        (fifth.as_str(), traffic.as_str(), 9, None),
    ] {
        let report = invoke(
            scene,
            workload,
            app.rules,
            &["run"],
            i32::from(victim.is_some()),
        );
        assert_eq!(report["requests"], 124_000);
        assert!(report["insufficient"].as_array().unwrap().is_empty());
        let routes = &report["routes"];
        assert_eq!(routes["edge.home"]["attempts"], 12_000);
        assert_eq!(routes["cards.build"]["attempts"], 12_000 * cards);
        assert_eq!(
            routes["maps_proxy.route"]["attempts"],
            12_000 * cards + 16_000
        );
        let lost = report["failed_requests"].as_u64().unwrap();
        assert_eq!(lost > 0, victim.is_some());
        for route in ["edge.quote", "courier_gateway.directions"] {
            assert_eq!(routes[route]["attempts"], 8_000);
            assert_eq!(
                routes[route]["failures"],
                if victim == Some(route) { lost } else { 0 }
            );
        }
        // A missing delivery promise prevents final pricing from starting.
        assert_eq!(
            routes["pricing.final"]["attempts"],
            8_000 - routes["edge.quote"]["failures"].as_u64().unwrap()
        );
        if let Some(route) = victim {
            // Pin the example's observed counts as well as the
            // independently derived traffic and causal checks above.
            assert_eq!(lost, if route == "edge.quote" { 1_730 } else { 137 });
            assert_eq!(routes["maps_proxy.route"]["reasons"]["deadline"], lost);
            assert!(
                report["violations"]
                    .as_object()
                    .unwrap()
                    .keys()
                    .any(|k| k.starts_with("user.") && k.ends_with(route))
            );
        } else {
            assert!(report["violations"].as_object().unwrap().is_empty());
            assert_eq!(routes["speed_db.read"]["attempts"], 12_000 * cards + 16_000);
            // Count each route in the healthy journey tree, including
            // repeated visits to the same service through different paths.
            let screens = 12_000 * (41 + 37 * cards);
            let quotes_and_navigation = 8_000 * (72 + 19);
            let menu_cart_tracking_inbox = 32_000 * 35 + 16_000 * 13 + 40_000 * 14 + 8_000 * 13;
            assert_eq!(
                report["operations"],
                screens + quotes_and_navigation + menu_cart_tracking_inbox
            );
            let active: std::collections::BTreeSet<_> = routes
                .as_object()
                .unwrap()
                .iter()
                .filter(|(_, row)| row["attempts"].as_u64().unwrap() > 0)
                .map(|(name, _)| name.split_once('.').unwrap().0)
                .collect();
            assert_eq!(active.len(), 100 + 20);
        }
    }
}

#[test]
#[cfg_attr(
    debug_assertions,
    ignore = "multi-million operation example, run with --release"
)]
fn dinner_rush_only_loses_quotes_when_four_proxies_share_the_slow_reads() {
    let app = example!("dinner-rush");
    let fifth = fifth_proxy(&app);
    for (scene, lost) in [(app.scene, 29_733), (fifth.as_str(), 0)] {
        let config = invoke(
            scene,
            app.traffic,
            app.rules,
            &["run", "--validate-only"],
            0,
        );
        assert_eq!(config["configuration"]["occurrences"], 0);
        let r = app.run(scene, &["run"], i32::from(lost > 0));
        let routes = &r["routes"];
        let cards = (200 * 180 + 1800 * 45) * 9;
        // Every page requests nine routes. Dispatch and navigation each
        // ask for one route per ms, regardless of demand from home pages.
        assert_eq!(r["requests"], 135 * 3400 + 45 * 16_000);
        assert_eq!(r["operation_ms"], r["occupancy_ms"]);
        assert_eq!(routes["travel.minutes"]["attempts"], cards);
        assert_eq!(routes["maps_proxy.route"]["attempts"], cards + 2 * 180_000);
        assert_eq!(r["failed_requests"], lost);
        assert_eq!(routes["edge.quote"]["failures"], lost);
        assert_eq!(routes["pricing.final"]["attempts"], 180_000 - lost);
        assert_eq!(routes["courier_gateway.directions"]["failures"], 0);
        if lost > 0 {
            assert_eq!(r["operations"], 74_024_825);
            assert_eq!(routes["maps_proxy.route"]["reasons"]["deadline"], lost);
            let findings = &r["violations"];
            assert_eq!(findings["user.quotes edge.quote"]["occurrences"], 30);
            assert_eq!(
                findings["latency_below_timeout maps_proxy.route"]["first_ms"],
                70_259
            );
        } else {
            assert_eq!(routes["speed_db.read"]["attempts"], cards + 2 * 180_000);
            assert_eq!(r["operations"], 74_704_500);
        }
    }
}

#[test]
#[cfg_attr(
    debug_assertions,
    ignore = "multi-million operation example, run with --release"
)]
fn sale_distinguishes_the_reserve_threshold_from_rejected_quotes() {
    let store = example!("black-friday");
    // Six quotes per millisecond need 120 sessions at 20 ms per price read.
    // The peak lasts three seconds. Each lost session costs 150 quotes.
    for replicas in [12, 13, 14, 15, 18] {
        let at_risk = replicas >= 13;
        let result = store.run(
            store.scene,
            &["run", "--replicas", &format!("search={replicas}")],
            i32::from(at_risk),
        );
        let sessions_left = 400 - replicas * 20;
        let lost = (120 - sessions_left).max(0) * 150;
        assert_eq!(result["requests"], 174_000);
        let routes = &result["routes"];
        assert_eq!(routes["storefront.results"]["attempts"], 90_000);
        assert_eq!(routes["storefront.results"]["failures"], 0);
        assert_eq!(routes["checkout.quote"]["attempts"], 24_000);
        assert_eq!(routes["checkout.quote"]["failures"], lost);
        assert_eq!(routes["catalog.price"]["failures"], lost);
        let violations = &result["violations"];
        // Full pool commitments cross the configured ceiling at 13.
        // Price reads only start getting refused two replicas later.
        assert_eq!(
            violations
                .get("database_pools_fit_capacity catalog")
                .is_some(),
            replicas * 22 + 4 * 34 > 400
        );
        assert_eq!(
            violations
                .get("database_connection_utilization catalog-0")
                .is_some(),
            at_risk
        );
        assert_eq!(
            violations
                .get("user.checkout_quote_availability checkout.quote")
                .is_some(),
            lost > 0
        );
    }
    let smaller_pools = store.edit("size: 22, min_size: 20", "size: 14, min_size: 12");
    let result = store.run(&smaller_pools, &["run", "--replicas", "search=18"], 0);
    assert_eq!(result["failed_requests"], 0);
    assert_eq!(result["peak_connections"]["catalog-0"], 18 * 12 + 120);
}

#[test]
#[cfg_attr(
    debug_assertions,
    ignore = "multi-million operation example, run with --release"
)]
fn retries_hurt_posting_only_while_abandoned_directory_calls_keep_workers() {
    let platform = example!("cascading-failure");
    let one_attempt = platform.edit("max_attempts: 2", "max_attempts: 1");
    let immediate = platform.edit("cancel_ms: 70", "cancel_ms: 0");
    // All three runs lose some workspace loads. Only one also blocks messages.
    let baseline = platform.run(&one_attempt, &["run"], 1);
    let retry = platform.run(platform.scene, &["run"], 1);
    let cancelled = platform.run(&immediate, &["run"], 1);
    for report in [&baseline, &retry, &cancelled] {
        assert_eq!(report["requests"], 135_000);
        assert_eq!(report["routes"]["messages.post"]["attempts"], 20_000);
    }
    let initial = &baseline["routes"]["directory.members"];
    assert_eq!(initial["attempts"], 75_000);
    assert_eq!(initial["detached_ms"], 2 * 15_000 * 70);
    assert_eq!(baseline["routes"]["messages.post"]["failures"], 0);
    assert_eq!(cancelled["routes"]["directory.members"]["detached"], 0);
    assert_eq!(cancelled["routes"]["messages.post"]["failures"], 0);
    let routes = &retry["routes"];
    assert_eq!(routes["directory.members"]["attempts"], 105_005);
    assert_eq!(baseline["routes"]["sync.open"]["failures"], 30_000);
    assert_eq!(routes["sync.open"]["failures"], 30_000 - 348);
    assert_eq!(baseline["routes"]["messages.post"]["p99_ms"], 8);
    assert_eq!(routes["messages.post"]["p99_ms"], 8);
    let lost = routes["messages.post"]["failures"].as_u64().unwrap();
    assert_eq!(lost, 3_998);
    assert_eq!(routes["directory.can_post"]["reasons"]["queue_full"], lost);
    assert_eq!(routes["permissions.check"]["failures"], 0);
}

#[test]
fn readme_command_reproduces_the_published_reports() {
    let readme = include_str!("../README.md");
    let block = |fence: &str, index| {
        readme
            .split(fence)
            .nth(index)
            .unwrap_or_else(|| panic!("missing README block {fence}"))
            .split_once("\n```")
            .unwrap()
            .0
    };
    // Run the documented arguments directly, never shell code from Markdown.
    let command = block("```bash\n", 1).replace("\\\n", " ");
    let mut args = command.split_whitespace();
    assert_eq!(args.next(), Some("rlab"));
    let mut cli = Command::new(env!("CARGO_BIN_EXE_rlab"));
    cli.args(args);
    let run = |cmd: &mut Command| {
        let output = cmd.output().unwrap();
        assert_eq!(
            output.status.code(),
            Some(1),
            "{cmd:?}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8(output.stdout).unwrap()
    };
    let text = run(&mut cli);
    let mut lines = text.lines();
    // The first text block contains the agent prompt, the second the report.
    for line in block("```text\n", 2).lines() {
        assert!(lines.any(|actual| actual == line), "missing line: {line}");
    }

    let report: Value = serde_yaml_ng::from_str(&run(cli.arg("--yaml"))).unwrap();
    let excerpt: Value = serde_yaml_ng::from_str(block("```yaml\n", 1)).unwrap();
    for (name, stats) in excerpt.as_object().unwrap() {
        assert_eq!(&report[0]["routes"][name], stats, "{name}");
    }
}

#[test]
#[cfg_attr(
    debug_assertions,
    ignore = "multi-million operation example, run with --release"
)]
fn a_longer_ranking_step_breaks_only_the_page_latency_objective() {
    let feed = example!("tail-latency");
    let quicker = feed.edit(
        "endpoint_name: score, protocol: http1, local_work_ms: 18",
        "endpoint_name: score, protocol: http1, local_work_ms: 10",
    );
    for (scene, ranking_ms, exit) in [(quicker.as_str(), 10, 0), (feed.scene, 18, 1)] {
        let result = feed.run(scene, &["run"], exit);
        assert_eq!(result["requests"], 60_000);
        assert_eq!(result["operations"], 60_000 * 43);
        assert_eq!(result["failed_requests"], 0);
        let routes = result["routes"].as_object().unwrap();
        assert_eq!(routes.len(), 43);
        for (route, stats) in routes {
            assert_eq!(stats["attempts"], 60_000, "{route}");
            if route != "feed.page" {
                assert!(stats["p99_ms"].as_u64().unwrap() <= 25, "{route}");
            }
        }
        // At least one slow shard in over 1% of pages. Enrichment takes
        // eight milliseconds and can start only after ranking succeeds.
        assert_eq!(routes["feed.page"]["p99_ms"], 78 + ranking_ms + 8);
        if exit == 1 {
            let findings = result["violations"].as_object().unwrap();
            assert_eq!(findings.len(), 1);
            assert!(findings.contains_key("user.feed_page_p99 feed.page"));
        }
    }
}
