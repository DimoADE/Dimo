import { execFileSync, spawnSync } from "node:child_process";
import { mkdtempSync, rmSync, symlinkSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { describe, expect, it } from "vitest";

import { helpText } from "./cli.js";

describe("plugin CLI help", () => {
  it("lists every init template including provider-catalog", () => {
    expect(helpText).toContain(
      "--template skill|mcp|file-tab|editor-tab|full|ts-worker|node-worker|python-worker|rust-worker|host-service|hooks|host-chrome|provider-import|provider-catalog|panel|kanban-view",
    );
  });

  it("executes when invoked through a symlink or Windows junction (pnpm bin layout)", () => {
    const pkgRoot = resolve(dirname(fileURLToPath(import.meta.url)), "..");
    const tmp = mkdtempSync(join(tmpdir(), "dimo-plugin-cli-link-"));
    const linkedPkg = join(tmp, "linked-plugin-cli");
    try {
      if (process.platform === "win32") {
        const res = spawnSync("cmd", ["/C", "mklink", "/J", linkedPkg, pkgRoot], {
          stdio: "ignore",
        });
        expect(res.status).toBe(0);
      } else {
        symlinkSync(pkgRoot, linkedPkg, "dir");
      }
      const stdout = execFileSync(
        process.execPath,
        [join(linkedPkg, "dist", "cli.js"), "--help"],
        { encoding: "utf8" },
      );
      expect(stdout).toContain("Dimo Plugin CLI");
    } finally {
      rmSync(tmp, { recursive: true, force: true });
    }
  });
});
