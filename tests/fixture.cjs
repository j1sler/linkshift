const { createInterface } = require("node:readline");
const { Demo } = require(
  require("node:path").join(require("../output.cjs"), "desktop/mock-engine"),
);
const data = new Demo().state;
createInterface({ input: process.stdin }).on("line", (line) => {
  const { id, op } = JSON.parse(line);
  if (op === "stopBoost") return process.exit(1);
  if (op === "startBoost") return console.log("invalid payload");
  console.log(JSON.stringify({ v: 1, event: "status", data }));
  console.log(JSON.stringify({ v: 1, id, result: data }));
});
