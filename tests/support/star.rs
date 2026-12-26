use serde_json::{Value, json};

pub fn star(n: usize, limit: u64, ticks: u64, seed: u64) -> (Value, Value) {
    let mut actors = vec![];
    let mut connections = vec![];
    let mut calls = vec![];
    for i in 0..=n {
        let name = format!("s{i}");
        let time = if i == 0 {
            json!(1)
        } else {
            json!({"points":[{"percentile":"p50","value":1},{"percentile":"p90","value":2},{"percentile":"p99","value":3},{"percentile":"p100","value":4}]})
        };
        actors.push(json!({"type":"service","name":name,"workers":300000,"routes":[{"endpoint_name":"get","protocol":"http1","local_work_ms":time}]}));
        if i > 0 {
            connections.push(json!({"target":name,"protocol":"http1","timeout_ms":10,"pool":{"size":if i==1{limit}else{8000}}}));
            calls.push(json!({"target":format!("{name}.get")}));
        }
    }
    actors[0]["connections"] = json!(connections);
    (
        json!({"actors":actors}),
        json!({"scenarios":[{"name":"test","seed":seed,"duration":format!("{ticks}ms"),"workload":[{"rps":1000000,"journey":"s0.get"}],"journeys":[{"entry":"s0.get","calls":calls}]}]}),
    )
}
