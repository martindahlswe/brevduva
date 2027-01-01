export function linuxBundles(target: string, asked?: string): string;
export function linuxReleaseFiles(version: string, arch: string, bundles: string): { bundle: string; name: string; key: string }[];
