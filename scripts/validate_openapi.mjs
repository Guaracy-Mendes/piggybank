import { createConfig, lint } from "@redocly/openapi-core";
const config = await createConfig({
  extends: ["spec"],
  rules: {
    struct: "error",
    "no-unresolved-refs": "error",
    "operation-operationId-unique": "error",
    "path-parameters-defined": "error",
  },
});
// The public contract by default; internal contracts when given as arguments.
const refs = process.argv.length > 2
  ? process.argv.slice(2)
  : [new URL("../contracts/openapi/implemented.json", import.meta.url).pathname];
const results = [];
for (const ref of refs) results.push(...(await lint({ ref, config })));
const failures = results.filter((problem) => problem.severity === "error");
if (failures.length) {
  for (const problem of failures)
    process.stderr.write(
      `${problem.ruleId}: ${problem.message} ${problem.location.map((location) => location.pointer).join(" ")}\n`,
    );
  process.exit(1);
}
process.stdout.write(
  `OpenAPI structural/reference/operation validation passed (${refs.length} file(s)).\n`,
);
