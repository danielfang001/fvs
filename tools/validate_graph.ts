// Run the Spec Graph Explorer's own validate() on a graph JSON file.
// usage (from the frontend repo): npx vite-node <fvs>/tools/validate_graph.ts <graph.json>
import { readFileSync } from "node:fs";
import { resolve } from "node:path";

const frontend = process.env.FRONTEND ?? process.cwd();
const { validate } = await import(resolve(frontend, "src/validate.ts"));
const file = process.argv[2];
const result = validate(JSON.parse(readFileSync(file, "utf8")));
if (result.ok) {
  const g = result.data.graph;
  console.log(`valid: ${g.nodes.length} nodes, ${g.edges.length} edges, ${g.prs.length} PRs, ${g.proofHistory.length} proof records`);
} else {
  for (const e of result.errors) console.log(`${e.code}: ${e.message}`);
  process.exit(1);
}
