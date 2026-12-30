/**
 * `--stylelint-version`: the Stylelint behaviour a run copies does not depend
 * on what `node_modules` holds.
 */

import { afterAll, describe, expect, test } from "bun:test";

import { cleanupProjects, config, makeProject, runGale, runGaleJson } from "./helpers";

afterAll(cleanupProjects);

// Stylelint appends the rule name to a custom message since 16.25.
const project = (installed: string) =>
  makeProject({
    "node_modules/stylelint/package.json": JSON.stringify({ version: installed }),
    ".stylelintrc.json": config({ "block-no-empty": [true, { message: "No empty blocks" }] }),
    "a.css": "a {}\n",
  });

const texts = (dir: string, ...args: string[]) =>
  runGaleJson(["a.css", ...args], { cwd: dir }).warnings().map((warning) => warning.text);

describe("--stylelint-version", () => {
  test("wins over an older installed Stylelint", () => {
    const { dir } = project("16.24.0");
    expect(texts(dir)).toEqual(["No empty blocks"]);
    expect(texts(dir, "--stylelint-version", "17.16.0")).toEqual([
      "No empty blocks (block-no-empty)",
    ]);
  });

  test("wins over a newer installed Stylelint", () => {
    const { dir } = project("17.16.0");
    expect(texts(dir, "--stylelint-version", "16.24.0")).toEqual(["No empty blocks"]);
  });

  test("is part of what the cache remembers", () => {
    const { dir } = makeProject({
      ".stylelintrc.json": config({ "block-no-empty": true }),
      "a.css": "a { color: red; }\n",
    });
    const run = (version: string) =>
      runGale(["a.css", "--cache", "--stylelint-version", version], {
        cwd: dir,
        env: { GALE_LOG: "debug" },
      });
    // The debug log may land on either stream.
    const hit = (version: string) => {
      const { stdout, stderr } = run(version);
      return /cache hit/i.test(stdout + stderr);
    };
    expect(hit("16.24.0")).toBe(false);
    expect(hit("16.24.0")).toBe(true);
    expect(hit("17.16.0")).toBe(false);
  });

  test.each(["17", "17.16", "17.x.0", "latest"])("rejects %s as a usage error", (version) => {
    const { dir } = project("17.16.0");
    const result = runGale(["a.css", "--stylelint-version", version], { cwd: dir });
    expect(result.exitCode).toBe(64);
    expect(result.stderr).toContain("MAJOR.MINOR.PATCH");
  });
});
