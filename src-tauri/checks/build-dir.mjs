// Where Cargo puts a build: the folder stage.mjs bundles from and the checks (smoke.mjs, app-checks.mjs) start the app
// from. target/ (or CARGO_TARGET_DIR), then the target triple when cross-building, then the profile's folder: release
// by default, or the one BREVDUVA_PROFILE names (CI builds once with the ci profile, for the packages and the tests).
import { join, resolve } from "node:path";

/** The profile to build with: the one asked for, else BREVDUVA_PROFILE, else release. Cargo's names only. */
export function cargoProfile(asked, env = process.env) {
  const profile = asked ?? (env.BREVDUVA_PROFILE || "release");
  if (!/^[A-Za-z0-9_-]+$/.test(profile)) throw new Error(`not a Cargo profile name: ${JSON.stringify(profile)}`);
  return profile;
}

/** The folder Cargo builds a profile into: dev and test into debug, bench into release, any other under its own name. */
export function profileFolder(profile) {
  return profile === "dev" || profile === "test" ? "debug" : profile === "bench" ? "release" : profile;
}

/** The build folder for a profile (and a cross-build's target triple), under root's target/ or CARGO_TARGET_DIR. */
export function buildDir({ root, profile, target, env = process.env }) {
  const targetDir = env.CARGO_TARGET_DIR ? resolve(env.CARGO_TARGET_DIR) : join(root, "target");
  return join(targetDir, ...(target ? [target] : []), profileFolder(cargoProfile(profile, env)));
}

/** The app's binary in that folder. */
export function appBinary({ root, profile, env = process.env, platform = process.platform }) {
  return join(buildDir({ root, profile, env }), platform === "win32" ? "brevduva.exe" : "brevduva");
}
