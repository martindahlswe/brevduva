// Types for start-release.mjs (the tests import it)
export function findFile(dir: string, name: string): boolean;
export function startCheck(options: { command: string; args?: string[]; seconds?: number; dbFile?: string; env?: NodeJS.ProcessEnv }): Promise<{ ok: boolean; reason: string; output: string }>;
export function releaseBinary(options: { root: string; env?: NodeJS.ProcessEnv; platform?: NodeJS.Platform }): string;
