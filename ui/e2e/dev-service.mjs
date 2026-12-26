// Starts the development service for the scripts that capture the documentation's screenshots.

import { spawn } from "node:child_process";
import path from "node:path";
import { fileURLToPath } from "node:url";

const repoRoot = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "../..");

/** Where the captures go. */
export const assetsDir = path.join(repoRoot, "docs/user/assets");

const devServiceBin = path.join(repoRoot, "target/debug/examples/dev-service");

/** Resolves with the running service's process and its URL, once it accepts requests. */
export function startDevService() {
  return new Promise((resolve, reject) => {
    const child = spawn(devServiceBin, ["127.0.0.1:0"], {
      stdio: ["ignore", "pipe", "pipe"],
    });
    let buffer = "";
    const onData = (chunk) => {
      buffer += chunk.toString();
      const match = /listening on (http:\/\/[^\s/]+)/.exec(buffer);
      if (match) {
        child.stderr.off("data", onData);
        resolve({ child, baseUrl: match[1] });
      }
    };
    child.stderr.on("data", onData);
    child.on("error", reject);
    child.on("exit", (code) => reject(new Error(`dev-service exited early with ${code}: ${buffer}`)));
  });
}
