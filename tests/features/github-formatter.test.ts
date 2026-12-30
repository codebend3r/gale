/**
 * The `github` formatter: GitHub Actions annotations, in the layout of the
 * formatter Stylelint removed in v17.
 */

import { afterAll, describe, expect, test } from "bun:test";
import { join } from "node:path";

import { cleanupProjects, config, makeProject, runGale, runGaleJson } from "./helpers";

afterAll(cleanupProjects);

describe("--formatter github", () => {
  test("prints one workflow command per problem", () => {
    const project = makeProject({
      ".stylelintrc.json": config({
        "color-hex-length": "short",
        "block-no-empty": [true, { severity: "warning" }],
      }),
      "a.css": "a { color: #ffffff; }\nb {}\n",
    });

    const [hex, empty] = runGaleJson(["a.css"], { cwd: project.dir }).warnings();
    const result = runGale(["--formatter", "github", "a.css"], { cwd: project.dir });

    const file = join(project.dir, "a.css");
    expect(result.exitCode).toBe(2);
    expect(result.stdout).toBe(
      [
        `::error file=${file},line=1,col=12,endLine=1,endColumn=19,title=Gale problem::${hex!.text}`,
        `::warning file=${file},line=2,col=3,endLine=2,endColumn=5,title=Gale problem::${empty!.text}`,
        "",
      ].join("\n"),
    );
  });

  test("keeps a message with a line break on one line", () => {
    const project = makeProject({
      ".stylelintrc.json": config({ "selector-max-id": 0 }),
      "a.css": "#a,\n#b > c\nd { top: 0; }\n",
    });

    const warnings = runGaleJson(["a.css"], { cwd: project.dir }).warnings();
    const result = runGale(["--formatter", "github", "a.css"], { cwd: project.dir });

    expect(warnings.some((w) => w.text.includes("\n"))).toBe(true);
    const lines = result.stdout.trimEnd().split("\n");
    expect(lines).toHaveLength(warnings.length);
    expect(result.stdout).toContain("%0A");
  });

  test("is chosen by the config's formatter key too", () => {
    const project = makeProject({
      ".stylelintrc.json": config({ "block-no-empty": true }, { formatter: "github" }),
      "a.css": "a {}\n",
      "b.css": "a { color: red; }\n",
    });

    expect(runGale(["a.css"], { cwd: project.dir }).stdout).toMatch(/^::error file=.+\n$/);
    expect(runGale(["b.css"], { cwd: project.dir }).stdout).toBe("");
  });
});
