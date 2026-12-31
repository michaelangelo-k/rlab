import { execFileSync } from "node:child_process";
import { configure } from "./fields.js";

const input = JSON.stringify({ jsonrpc: "2.0", id: 1, method: "system.schema", params: {} }) + "\n";
const { result } = JSON.parse(
  execFileSync(process.env.RLAB ?? "../target/release/rlab", ["api", "--stdio"], { input }),
);
configure(result.data);
