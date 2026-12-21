const { join } = require("node:path");
const { createHash } = require("node:crypto");
const id = createHash("sha256")
  .update(__dirname.toLowerCase())
  .digest("hex")
  .slice(0, 12);
module.exports = join(
  process.env.LOCALAPPDATA || require("node:os").tmpdir(),
  "LinkShift",
  "builds",
  id,
);
