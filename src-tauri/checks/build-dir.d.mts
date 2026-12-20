// Types for build-dir.mjs (the tests import it)
export function cargoProfile(asked?: string, env?: NodeJS.ProcessEnv): string;
export function profileFolder(profile: string): string;
export function buildDir(options: { root: string; profile?: string; target?: string; env?: NodeJS.ProcessEnv }): string;
export function appBinary(options: { root: string; profile?: string; env?: NodeJS.ProcessEnv; platform?: NodeJS.Platform }): string;
