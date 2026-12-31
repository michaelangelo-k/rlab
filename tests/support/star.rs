use serde_json::{Value, json};

pub fn star(n: usize, limit: u64, ticks: u64) -> (Value, Value) {
    let mut actors = vec![];
    let mut connections = vec![];
    let mut calls = vec![];
    for i in 0..=n {
        let name = format!("s{i}");
        let time = json!({"p0":1,"p100":1});
        actors.push(json!({"id":name,"name":name,"workers":300000,"routes":[{"id":"get","endpoint_name":"get","protocol":"http1","latency_ms":time}]}));
        if i > 0 {
            connections.push(json!({"target":name,"protocol":"http1","timeout_ms":10,"pool":{"size":if i==1{limit}else{8000}}}));
            calls.push(json!({"id":format!("c{i:05}"),"target":format!("{name}.get")}));
        }
    }
    actors[0]["connections"] = json!(connections);
    (
        json!({"actors":actors}),
        json!({"scenarios":[{"name":"test","duration":format!("{ticks}ms"),"workload":[{"id":"w0001","rps":1000000,"journey":"s0.get"}],"journeys":[{"entry":"s0.get","calls":calls}]}]}),
    )
}
