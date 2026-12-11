// Runs NCMail's service as Brevduva ships it: the changes scripts/build.mjs makes to its source while bundling that
// change what it answers (scripts/styles.mjs: a message's own simple CSS rules) are made here as it loads, so the
// comparison holds the Rust service to the shipped app, not to NCMail. Loaded with --import before tsx, whose loader
// then compiles the changed source. (module.registerHooks runs in the thread after tsx has read the file, so the older
// register() it is.) Every change must be found, as in the build.
import { register } from "node:module";

register("./brevduva-patches-hook.mjs", import.meta.url);
