// THIRD-PARTY-NOTICES.txt: the third-party code in one package of the app and every license text it asks to be
// passed on with it (from the license audit of 2026-12-13). Read from what is already on this computer, so nothing is installed:
// the Rust crates from `cargo metadata` and their folders in Cargo's registry, the UI's JavaScript packages from
// node_modules, and the hand-kept texts in scripts/notices/ for the C code and the assets.
//   node scripts/notices.mjs --out <file> [--target <rust triple>] [--postgres <folder>]
//       --target   the system the package is for (default: this one); each system's build has its own crates
//       --postgres the PostgreSQL folder the package carries (1.x only), so its libraries are listed
//   node scripts/notices.mjs --check [--target <triple>]
//       fails when a crate or package that ships has no license, or one not on ALLOWED (CI)
import { execFileSync } from "node:child_process";
import { existsSync, readdirSync, readFileSync, realpathSync, statSync, writeFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

const root = join(dirname(fileURLToPath(import.meta.url)), "..");
const texts = join(root, "scripts", "notices");
const arg = (name) => { const i = process.argv.indexOf(name); return i > 0 ? process.argv[i + 1] : undefined; };
const check = process.argv.includes("--check");
const out = arg("--out");
if (!check && !out) throw new Error("usage: node scripts/notices.mjs --out <file> [--target <triple>] [--postgres <dir>] | --check");

/** The licenses a shipped crate or package may use, as we pick them from its license expression. New ones need a look. */
const ALLOWED = ["MIT", "MIT-0", "Apache-2.0", "ISC", "BSD-2-Clause", "BSD-3-Clause", "Zlib", "0BSD", "Unicode-3.0", "MPL-2.0", "CDLA-Permissive-2.0", "Unlicense", "BSL-1.0", "CC0-1.0"];
/** Which one we pick when there is a choice: the one that asks least, and whose text the package most often carries. */
const PREFER = ["MIT", "Apache-2.0", "ISC", "BSD-3-Clause", "BSD-2-Clause", "Zlib", "0BSD", "MIT-0", "Unlicense", "CC0-1.0", "BSL-1.0", "Unicode-3.0", "MPL-2.0", "CDLA-Permissive-2.0"];

// ---- the license texts -------------------------------------------------------------------------------------------

const MIT_BODY = `Permission is hereby granted, free of charge, to any person obtaining a copy
of this software and associated documentation files (the "Software"), to deal
in the Software without restriction, including without limitation the rights
to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
copies of the Software, and to permit persons to whom the Software is
furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all
copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
SOFTWARE.`;
const ISC_BODY = `Permission to use, copy, modify, and/or distribute this software for any
purpose with or without fee is hereby granted, provided that the above
copyright notice and this permission notice appear in all copies.

THE SOFTWARE IS PROVIDED "AS IS" AND THE AUTHOR DISCLAIMS ALL WARRANTIES
WITH REGARD TO THIS SOFTWARE INCLUDING ALL IMPLIED WARRANTIES OF
MERCHANTABILITY AND FITNESS. IN NO EVENT SHALL THE AUTHOR BE LIABLE FOR
ANY SPECIAL, DIRECT, INDIRECT, OR CONSEQUENTIAL DAMAGES OR ANY DAMAGES
WHATSOEVER RESULTING FROM LOSS OF USE, DATA OR PROFITS, WHETHER IN AN
ACTION OF CONTRACT, NEGLIGENCE OR OTHER TORTIOUS ACTION, ARISING OUT OF
OR IN CONNECTION WITH THE USE OR PERFORMANCE OF THIS SOFTWARE.`;
const bsd = (three) => `Redistribution and use in source and binary forms, with or without
modification, are permitted provided that the following conditions are met:

1. Redistributions of source code must retain the above copyright notice, this
   list of conditions and the following disclaimer.

2. Redistributions in binary form must reproduce the above copyright notice,
   this list of conditions and the following disclaimer in the documentation
   and/or other materials provided with the distribution.
${three ? `
3. Neither the name of the copyright holder nor the names of its
   contributors may be used to endorse or promote products derived from
   this software without specific prior written permission.
` : ""}
THIS SOFTWARE IS PROVIDED BY THE COPYRIGHT HOLDERS AND CONTRIBUTORS "AS IS"
AND ANY EXPRESS OR IMPLIED WARRANTIES, INCLUDING, BUT NOT LIMITED TO, THE
IMPLIED WARRANTIES OF MERCHANTABILITY AND FITNESS FOR A PARTICULAR PURPOSE ARE
DISCLAIMED. IN NO EVENT SHALL THE COPYRIGHT HOLDER OR CONTRIBUTORS BE LIABLE
FOR ANY DIRECT, INDIRECT, INCIDENTAL, SPECIAL, EXEMPLARY, OR CONSEQUENTIAL
DAMAGES (INCLUDING, BUT NOT LIMITED TO, PROCUREMENT OF SUBSTITUTE GOODS OR
SERVICES; LOSS OF USE, DATA, OR PROFITS; OR BUSINESS INTERRUPTION) HOWEVER
CAUSED AND ON ANY THEORY OF LIABILITY, WHETHER IN CONTRACT, STRICT LIABILITY,
OR TORT (INCLUDING NEGLIGENCE OR OTHERWISE) ARISING IN ANY WAY OUT OF THE USE
OF THIS SOFTWARE, EVEN IF ADVISED OF THE POSSIBILITY OF SUCH DAMAGE.`;
const ZLIB_BODY = `This software is provided 'as-is', without any express or implied
warranty. In no event will the authors be held liable for any damages
arising from the use of this software.

Permission is granted to anyone to use this software for any purpose,
including commercial applications, and to alter it and redistribute it
freely, subject to the following restrictions:

1. The origin of this software must not be misrepresented; you must not
   claim that you wrote the original software. If you use this software
   in a product, an acknowledgment in the product documentation would be
   appreciated but is not required.
2. Altered source versions must be plainly marked as such, and must not be
   misrepresented as being the original software.
3. This notice may not be removed or altered from any source distribution.`;
const read = (p) => readFileSync(p, "utf8");
const APACHE = read(join(root, "LICENSE"));
const MPL = read(join(root, "LICENSES", "MPL-2.0.txt"));
/** Whom a copyright line names when the package names no authors. */
const nobody = (name, repo) => `the ${name} authors${repo ? ` (${repo.replace(/^git\+/, "")})` : ""}`;
const copyright = (who) => (who ? `Copyright (c) ${who}\n\n` : "");
/** A license's standard text, for a package that names the license but carries no text of it. */
function standard(id, who) {
  switch (id) {
    case "MIT": return `MIT License\n\n${copyright(who)}${MIT_BODY}`;
    case "ISC": return `ISC License\n\n${copyright(who)}${ISC_BODY}`;
    case "BSD-2-Clause": return `BSD 2-Clause License\n\n${copyright(who)}${bsd(false)}`;
    case "BSD-3-Clause": return `BSD 3-Clause License\n\n${copyright(who)}${bsd(true)}`;
    case "Zlib": return `zlib License\n\n${copyright(who)}${ZLIB_BODY}`;
    case "Apache-2.0": return APACHE;
    case "MPL-2.0": return MPL;
    default: return null;
  }
}

/** What license a text is, from its words (several, for a file that holds more than one). */
function kinds(text) {
  const t = text.replace(/\s+/g, " ");
  const k = [];
  if (/Permission is hereby granted, free of charge/i.test(t)) k.push("MIT");
  if (/Apache License,? Version 2\.0/i.test(t) && /TERMS AND CONDITIONS/i.test(t)) k.push("Apache-2.0");
  if (/Permission to use, copy, modify, and\/?or distribute this software/i.test(t)) k.push(/copyright notice and this permission notice appear/i.test(t) ? "ISC" : "0BSD");
  if (/Redistribution and use in source and binary forms/i.test(t)) k.push(/Neither the name/i.test(t) ? "BSD-3-Clause" : "BSD-2-Clause");
  if (/provided 'as-is', without any express or implied/i.test(t)) k.push("Zlib");
  if (/UNICODE LICENSE V3|UNICODE, INC\. LICENSE AGREEMENT/i.test(t)) k.push("Unicode-3.0");
  if (/Mozilla Public License,? Version 2\.0/i.test(t)) k.push("MPL-2.0");
  if (/Community Data License Agreement/i.test(t)) k.push("CDLA-Permissive-2.0");
  if (/This is free and unencumbered software/i.test(t)) k.push("Unlicense");
  if (/Boost Software License/i.test(t)) k.push("BSL-1.0");
  if (/CC0 1\.0|Creative Commons Legal Code/i.test(t)) k.push("CC0-1.0");
  return k;
}

/** The license expression's parts that all apply ("AND"), each with its choices ("OR"). Good enough for crates.io. */
function parse(expr) {
  const e = expr.replace(/\s*\/\s*/g, " OR ").replace(/\s+WITH\s+[\w.-]+/g, "");
  return e.split(/\s+AND\s+/).map((part) => part.replace(/[()]/g, "").split(/\s+OR\s+/).map((s) => s.trim()).filter(Boolean));
}

const licenseFiles = (dir) => readdirSync(dir).filter((f) => /^(licen[cs]e|copying|unlicense|copyright)/i.test(f) && statSync(join(dir, f)).isFile());
const noticeFiles = (dir) => readdirSync(dir).filter((f) => /^notice/i.test(f) && statSync(join(dir, f)).isFile());

/**
 * What a package must pass on: for each part of its license, the choice we take and its text from the package
 * (or the standard text with its authors, when it carries none), and its NOTICE files (Apache-2.0 §4(d)).
 */
function obligations(name, version, expr, dir, who) {
  const files = licenseFiles(dir).map((f) => ({ f, text: read(join(dir, f)) })).map((x) => ({ ...x, kinds: kinds(x.text) }));
  const parts = parse(expr);
  const picked = [];
  const found = [];
  const problems = [];
  for (const choices of parts) {
    const order = [...choices].sort((a, b) => (PREFER.indexOf(a) + 1 || 99) - (PREFER.indexOf(b) + 1 || 99));
    const id = order.find((c) => files.some((x) => x.kinds.includes(c))) ?? order[0];
    picked.push(id);
    if (!ALLOWED.includes(id)) problems.push(`${name} ${version}: ${expr} (picked ${id}, not on the allowed list)`);
    const file = files.find((x) => x.kinds.includes(id));
    if (file) found.push(file.text);
    else if (["Unlicense", "CC0-1.0", "0BSD", "MIT-0"].includes(id)) continue; // ask for nothing to be passed on
    else {
      const s = standard(id, who);
      if (s) found.push(s);
      else problems.push(`${name} ${version}: no text for ${id}`);
    }
  }
  // a crate whose own files say more than its expression (ring's BoringSSL and ISC parts, say): all of them
  if (parts.length > 1) for (const x of files) if (!found.includes(x.text)) found.push(x.text);
  for (const f of noticeFiles(dir)) found.push(read(join(dir, f)));
  return { picked, texts: found, problems };
}

// ---- what the package carries --------------------------------------------------------------------------------------

/** text (whitespace-normalised) -> { text, users }: each text once, with everything that uses it. */
const groups = new Map();
const problems = [];
function use(label, list) {
  for (const text of list) {
    const key = text.replace(/\s+/g, " ").trim();
    const g = groups.get(key) ?? groups.set(key, { text: text.trim(), users: new Set() }).get(key);
    g.users.add(label);
  }
}

// Rust: what the app's binary is built from on the target system (normal dependencies of the brevduva package, not
// the build-only ones or the compiler's proc-macros), as the license audit counted them
const target = arg("--target") ?? execFileSync("rustc", ["-vV"], { encoding: "utf8" }).match(/^host: (.+)$/m)[1];
const meta = JSON.parse(execFileSync("cargo", ["metadata", "--format-version", "1", "--locked", "--filter-platform", target], { cwd: root, encoding: "utf8", maxBuffer: 256 * 1024 * 1024 }));
const pkgs = new Map(meta.packages.map((p) => [p.id, p]));
const nodes = new Map(meta.resolve.nodes.map((n) => [n.id, n]));
const members = new Set(meta.workspace_members);
const app = meta.packages.find((p) => p.name === "brevduva" && members.has(p.id));
const shipped = new Set();
for (const stack = [app.id]; stack.length;) {
  const id = stack.pop();
  if (shipped.has(id)) continue;
  shipped.add(id);
  for (const d of nodes.get(id).deps) if (d.dep_kinds.some((k) => k.kind === null)) stack.push(d.pkg);
}
const crates = [...shipped].map((id) => pkgs.get(id))
  .filter((p) => !members.has(p.id) && !p.targets.some((t) => t.kind.includes("proc-macro")))
  .sort((a, b) => a.name.localeCompare(b.name) || a.version.localeCompare(b.version, undefined, { numeric: true }));
for (const p of crates) {
  const label = `${p.name} ${p.version}`;
  if (!p.license) { problems.push(`${label}: no license in Cargo.toml${p.license_file ? ` (license-file ${p.license_file}, needs a look)` : ""}`); continue; }
  const o = obligations(p.name, p.version, p.license, dirname(p.manifest_path), p.authors.map((a) => a.replace(/\s*<[^>]*>/, "")).join(", ") || nobody(p.name, p.repository));
  problems.push(...o.problems);
  use(label, o.texts);
}

// JavaScript: what Vite bundles into the UI (the dependencies of ui/ and ui/shared/; types are left out at build)
const resolvePkg = (from, name) => {
  for (let d = from; ; d = dirname(d)) {
    const p = join(d, "node_modules", name, "package.json");
    if (existsSync(p)) return realpathSync(dirname(p));
    if (dirname(d) === d) return null;
  }
};
const js = new Map();
const visit = (dir) => {
  const pj = JSON.parse(read(join(dir, "package.json")));
  const key = `${pj.name} ${pj.version}`;
  if (js.has(key)) return;
  js.set(key, { pj, dir });
  for (const n of Object.keys({ ...pj.dependencies, ...pj.optionalDependencies, ...pj.peerDependencies })) {
    const d = resolvePkg(dir, n);
    if (d) visit(d);
    // an optional or peer one may be missing; a dependency that is missing means node_modules isn't installed here
    else if (pj.dependencies?.[n]) throw new Error(`${n} (a dependency of ${pj.name}) is not in node_modules: run pnpm install first`);
  }
};
for (const d of ["ui", "ui/shared"]) visit(realpathSync(join(root, d)));
const bundled = [...js.entries()].filter(([, { pj }]) => !pj.name.startsWith("@brevduva/") && !pj.name.startsWith("@types/") && pj.name !== "csstype")
  .sort(([a], [b]) => a.localeCompare(b));
for (const [label, { pj, dir }] of bundled) {
  const expr = typeof pj.license === "string" ? pj.license : null;
  if (!expr) { problems.push(`${label}: no license in package.json`); continue; }
  const who = (typeof pj.author === "string" ? pj.author.replace(/\s*[<(].*$/, "") : pj.author?.name) || nobody(pj.name, typeof pj.repository === "string" ? pj.repository : pj.repository?.url);
  const o = obligations(pj.name, pj.version, expr, dir, who);
  problems.push(...o.problems);
  use(`${label} (JavaScript)`, o.texts);
}

if (check) {
  if (problems.length) {
    console.error(`License check (${target}): ${problems.length} to look at\n  ${problems.join("\n  ")}`);
    console.error("Add the license to ALLOWED in scripts/notices.mjs only once it is clear what it asks for when the app is distributed.");
    process.exit(1);
  }
  console.log(`License check (${target}): ${crates.length} crates and ${bundled.length} JavaScript packages, all allowed`);
  process.exit(0);
}
if (problems.length) throw new Error(`no notices for:\n  ${problems.join("\n  ")}`);

// The C code and the assets that don't come with a package's license file of their own
const llama = meta.packages.find((p) => p.name === "llama-cpp-sys-2");
const other = [];
if (llama && shipped.has(llama.id)) {
  const src = join(dirname(llama.manifest_path), "llama.cpp");
  other.push(["llama.cpp and ggml (in llama-cpp-sys-2)", [read(join(src, "LICENSE"))]]);
  other.push(["cpp-httplib (in llama.cpp)", [read(join(src, "vendor", "cpp-httplib", "LICENSE"))]]);
  other.push(["nlohmann/json (in llama.cpp)", [standard("MIT", "2013-2025 Niels Lohmann <https://nlohmann.me>")]]);
}
other.push(["ical.js 2.2.1, from which core/dav/src/ical/mod.rs, recur.rs and time.rs are derived (their source: https://github.com/martindahlswe/brevduva)", [`Portions Copyright (C) Philipp Kewisch and the ical.js contributors (https://github.com/kewisch/ical.js)\n\n${MPL}`]]);
other.push(["Feather icons (ui/src/icons.tsx)", [standard("MIT", "2013-2023 Cole Bemis")]]);
other.push(["Lucide icons (ui/src/icons.tsx)", [`ISC License\n\nCopyright (c) for portions of Lucide are held by Cole Bemis 2013-2022 as part of Feather (MIT). All other copyright (c) for Lucide are held by Lucide Contributors 2022.\n\n${ISC_BODY}`]]);
other.push(["imapflow 2.12.2's special-use folder names (core/mail/src/special_use_names.rs)", [standard("MIT", "2020-2024 Postal Systems OÜ")]]);
for (const [label, list] of other) use(label, list);

// PostgreSQL, which the 1.x packages carry to move 0.12's data (stage.mjs); its libraries as this package has them
const pg = arg("--postgres");
const pgLines = [];
if (pg && existsSync(join(pg, "bin"))) {
  const libs = [join(pg, "lib"), join(pg, "bin")].filter(existsSync).flatMap((d) => readdirSync(d)).join(" ");
  const has = (re) => re.test(libs);
  const POSTGRES = `PostgreSQL Database Management System
(formerly known as Postgres, then as Postgres95)

Portions Copyright (c) 1996-2026, The PostgreSQL Global Development Group

Portions Copyright (c) 1994, The Regents of the University of California

Permission to use, copy, modify, and distribute this software and its
documentation for any purpose, without fee, and without a written agreement
is hereby granted, provided that the above copyright notice and this
paragraph and the following two paragraphs appear in all copies.

IN NO EVENT SHALL THE UNIVERSITY OF CALIFORNIA BE LIABLE TO ANY PARTY FOR
DIRECT, INDIRECT, SPECIAL, INCIDENTAL, OR CONSEQUENTIAL DAMAGES, INCLUDING
LOST PROFITS, ARISING OUT OF THE USE OF THIS SOFTWARE AND ITS
DOCUMENTATION, EVEN IF THE UNIVERSITY OF CALIFORNIA HAS BEEN ADVISED OF THE
POSSIBILITY OF SUCH DAMAGE.

THE UNIVERSITY OF CALIFORNIA SPECIFICALLY DISCLAIMS ANY WARRANTIES,
INCLUDING, BUT NOT LIMITED TO, THE IMPLIED WARRANTIES OF MERCHANTABILITY
AND FITNESS FOR A PARTICULAR PURPOSE.  THE SOFTWARE PROVIDED HEREUNDER IS
ON AN "AS IS" BASIS, AND THE UNIVERSITY OF CALIFORNIA HAS NO OBLIGATIONS TO
PROVIDE MAINTENANCE, SUPPORT, UPDATES, ENHANCEMENTS, OR MODIFICATIONS.`;
  use("PostgreSQL 17 (postgres/)", [POSTGRES]);
  // OpenSSL 3 is Apache-2.0; the 1.1 the Linux package carries is under the OpenSSL and SSLeay licenses
  const openssl11 = has(/libssl\.so\.1\.1|libssl-1_1|libssl\.1\.1/);
  if (has(/ssl|crypto/) && !openssl11) use("OpenSSL 3 (postgres/lib), Copyright (c) 1998-2025 The OpenSSL Project Authors, Copyright (c) 1995-1998 Eric A. Young, Tim J. Hudson", [APACHE]);
  if (openssl11) pgLines.push("OpenSSL 1.1.1 (libssl, libcrypto): Copyright (c) 1998-2018 The OpenSSL Project and Copyright (C) 1995-1998 Eric Young (eay@cryptsoft.com), under the OpenSSL License and the original SSLeay License. Full text: https://www.openssl.org/source/license-openssl-ssleay.txt. This product includes software developed by the OpenSSL Project for use in the OpenSSL Toolkit (http://www.openssl.org/). This product includes cryptographic software written by Eric Young (eay@cryptsoft.com). This product includes software written by Tim Hudson (tjh@cryptsoft.com).");
  if (has(/xml2/)) use("libxml2 (postgres/lib)", [read(join(texts, "libxml2.txt"))]);
  if (has(/xslt/)) use("libxslt (postgres/lib)", [read(join(texts, "libxslt.txt"))]);
  if (has(/libz[.-]|zlib/)) use("zlib (postgres/lib)", [read(join(texts, "zlib.txt"))]);
  if (has(/zstd/)) use("zstd (postgres/lib)", [read(join(texts, "zstd.txt"))]);
  if (has(/lz4/)) use("lz4 (postgres/lib)", [standard("BSD-2-Clause", "2011-2020, Yann Collet")]);
  if (has(/iconv/)) use("GNU libiconv (postgres/lib), Copyright (C) 1999-2023 Free Software Foundation, Inc.; see the source offer above", [read(join(texts, "LGPL-2.1.txt"))]);
  if (has(/intl/)) use("GNU gettext's libintl (postgres/bin), Copyright (C) Free Software Foundation, Inc.; see the source offer above", [read(join(texts, "LGPL-2.1.txt"))]);
  if (has(/libedit/)) use("libedit (postgres/lib)", [standard("BSD-3-Clause", "1992, 1993 The Regents of the University of California; The NetBSD Foundation, Inc.")]);
  if (has(/libuuid/)) use("libuuid from util-linux (postgres/lib)", [standard("BSD-3-Clause", "1996, 1997 Theodore Ts'o")]);
  if (has(/winpthread/)) use("winpthreads from MinGW-w64 (postgres/bin)", [standard("MIT", "2011 mingw-w64 project")]);
  if (has(/libcurl/)) use("curl's libcurl (postgres/bin)", [`COPYRIGHT AND PERMISSION NOTICE

Copyright (c) 1996 - 2025, Daniel Stenberg, <daniel@haxx.se>, and many
contributors, see the THANKS file.

All rights reserved.

Permission to use, copy, modify, and distribute this software for any purpose
with or without fee is hereby granted, provided that the above copyright
notice and this permission notice appear in all copies.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT OF THIRD PARTY RIGHTS. IN
NO EVENT SHALL THE AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM,
DAMAGES OR OTHER LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR
OTHERWISE, ARISING FROM, OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE
OR OTHER DEALINGS IN THE SOFTWARE.

Except as contained in this notice, the name of a copyright holder shall not
be used in advertising or otherwise to promote the sale, use or other dealings
in this Software without prior written authorization of the copyright holder.`]);
  // texts not on this computer when this was written: the copyright, the license and where its full text is
  const icu = libs.match(/icu\D{0,8}?(\d{2})(?:\D|$)/)?.[1];
  if (icu) pgLines.push(`ICU ${icu} (libicu*, icu*.dll): Copyright (c) 1991 and later Unicode, Inc. and others, under the ICU license (Unicode license). Full text: https://github.com/unicode-org/icu/blob/release-${icu}-1/icu4c/LICENSE`);
  if (has(/krb5|gssapi|com_err/)) pgLines.push("MIT Kerberos (libkrb5, libgssapi_krb5, libk5crypto, libkrb5support, libcom_err): Copyright (C) 1985-2024 by the Massachusetts Institute of Technology and others, under the MIT Kerberos license (BSD-style). Full text: https://web.mit.edu/kerberos/krb5-latest/doc/mitK5license.html");
  if (has(/ossp-uuid/)) pgLines.push("OSSP uuid (libossp-uuid): Copyright (c) 2004-2008 Ralf S. Engelschall and The OSSP Project, under the OSSP uuid license (MIT-style). Full text: http://www.ossp.org/pkg/lib/uuid/");
  if (has(/lzma/)) pgLines.push("liblzma (XZ Utils): in the public domain.");
  if (has(/^wx|\swx/)) pgLines.push("wxWidgets 3.2 (wx*.dll, from EDB's PostgreSQL build): Copyright (c) 1998-2005 Julian Smart, Robert Roebling et al, under the wxWindows Library Licence 3.1 (the GNU LGPL 2 with an exception for binary distribution). Full text: https://www.wxwidgets.org/about/licence/");
  if (has(/iconv|intl/)) pgLines.push(`${has(/intl/) ? "GNU libiconv and libintl are" : "GNU libiconv is"} under the GNU Lesser General Public License 2.1 or later (text below). You may replace ${has(/intl/) ? "them" : "it"} with your own build of the same library. The source: https://ftp.gnu.org/gnu/libiconv/${has(/intl/) ? " and https://ftp.gnu.org/gnu/gettext/" : ""}; and for three years from the release of this version of Brevduva, we send the exact source of the version in it to anyone who asks at https://github.com/martindahlswe/brevduva/issues.`);
}

// Linux: the AppImage (not the .deb or .rpm, which use the system's own) also carries system libraries from the Ubuntu
// it was built on (linuxdeploy). It copies their Debian copyright files in, but not the texts those point to in
// /usr/share/common-licenses, nor the files of a few packages: both are here (checked on 1.2.2's AppImage)
const linuxLines = [];
if (target.includes("linux")) {
  linuxLines.push(
    "The AppImage also carries system libraries from Ubuntu 22.04 (jammy) that the app needs: WebKitGTK, GTK 3, GLib, libsoup, GStreamer, Pango, cairo, HarfBuzz, the Ayatana tray libraries and what they use. The .deb and .rpm use the system's own instead.",
    "Each one's Debian copyright file is in the AppImage at usr/share/doc/<package>/copyright. The license texts those files refer to in /usr/share/common-licenses (GPL-2, GPL-3, LGPL-2, LGPL-2.1, LGPL-3, Apache-2.0, MPL-2.0) are below. Where a file offers a choice (cairo, Pango and WebKitGTK also offer MPL-1.1), the LGPL is the one taken.",
    "Packages whose copyright file isn't in the AppImage: libayatana-appindicator3-1 (Copyright Canonical Ltd., LGPL-2.1 or LGPL-3), libbz2-1.0 (Copyright Julian Seward, the bzip2 license, BSD-style), libcap2 (Copyright Andrew G. Morgan and others, BSD-3-Clause or GPL-2), libkeyutils1 (Copyright Red Hat, Inc., LGPL-2.1 or later), libselinux1 (public domain), libdbus-1-3 (Copyright Red Hat, Inc. and others, AFL-2.1 or GPL-2 or later; GPL-2 taken), libpcre3 (Copyright University of Cambridge, BSD-3-Clause).",
    "Some of these libraries are under the GNU GPL (libjbig0 GPL-2 or later; parts of libayatana-indicator3-7 and libayatana-ido3-0.4-0 GPL-3) or the GNU LGPL. Brevduva itself is Apache-2.0, which may be combined with GPL-3 code, and its complete source is at https://github.com/martindahlswe/brevduva. The source of the libraries: the Ubuntu 22.04 source packages of the same versions (https://launchpad.net/ubuntu/jammy); and for three years from the release of this version of Brevduva, we send the exact source of any of them to anyone who asks at https://github.com/martindahlswe/brevduva/issues.",
  );
  use("Ubuntu libraries in the AppImage under the GNU GPL version 2 (/usr/share/common-licenses/GPL-2)", [read(join(texts, "GPL-2.0.txt"))]);
  use("Ubuntu libraries in the AppImage under the GNU GPL version 3 (/usr/share/common-licenses/GPL-3)", [read(join(texts, "GPL-3.0.txt"))]);
  use("Ubuntu libraries in the AppImage under the GNU LGPL version 2 (/usr/share/common-licenses/LGPL-2)", [read(join(texts, "LGPL-2.0.txt"))]);
  use("Ubuntu libraries in the AppImage under the GNU LGPL version 2.1 (/usr/share/common-licenses/LGPL-2.1)", [read(join(texts, "LGPL-2.1.txt"))]);
  use("Ubuntu libraries in the AppImage under the GNU LGPL version 3 (/usr/share/common-licenses/LGPL-3)", [read(join(texts, "LGPL-3.0.txt"))]);
  use("Ubuntu libraries in the AppImage under the Apache License 2.0 (/usr/share/common-licenses/Apache-2.0)", [APACHE]);
  use("Ubuntu libraries in the AppImage under the Mozilla Public License 2.0 (/usr/share/common-licenses/MPL-2.0)", [MPL]);
}

// ---- the file ------------------------------------------------------------------------------------------------------

const rule = "=".repeat(100);
const version = JSON.parse(read(join(root, "package.json"))).version;
const head = `Brevduva ${version}: third-party notices (${target})
${rule}

Brevduva is licensed under the Apache License, Version 2.0 (below), except for three files derived from ical.js,
which are under the Mozilla Public License 2.0. Its source: https://github.com/martindahlswe/brevduva

This package also carries the third-party code listed here. Each license text below is followed by the code it
applies to. Generated by scripts/notices.mjs.

${rule}
NOTICE
${rule}

${read(join(root, "NOTICE")).trim()}

${rule}
LICENSE (Brevduva)
${rule}

${APACHE.trim()}
`;
const list = (title, items) => `\n${rule}\n${title}\n${rule}\n\n${items.join("\n")}\n`;
let body = head;
body += list(`Rust crates compiled into the app (${crates.length})`, crates.map((p) => `${p.name} ${p.version}  (${p.license})${p.repository ? `  ${p.repository}` : ""}`));
body += list(`JavaScript packages in the app's interface (${bundled.length})`, bundled.map(([label, { pj }]) => `${label}  (${pj.license})`));
body += list("Other code in the app", other.map(([label]) => label));
if (linuxLines.length) body += list("System libraries in the Linux AppImage", linuxLines.flatMap((l) => [l, ""]));
if (pg && existsSync(join(pg, "bin"))) body += list("PostgreSQL and its libraries (postgres/), only to move data from Brevduva 0.12", [...pgLines, "", "The others (PostgreSQL itself and the libraries not named above) have their license texts below."]);
body += `\n${rule}\nLicense texts\n${rule}\n`;
for (const g of [...groups.values()].sort((a, b) => b.users.size - a.users.size)) {
  body += `\n${"-".repeat(100)}\nUsed by: ${[...g.users].join(", ")}\n${"-".repeat(100)}\n\n${g.text}\n`;
}
writeFileSync(out, body);
console.log(`${out}: ${crates.length} crates, ${bundled.length} JavaScript packages, ${other.length} others${pg ? ", PostgreSQL" : ""}; ${groups.size} license texts, ${(body.length / 1024).toFixed(0)} KB`);
