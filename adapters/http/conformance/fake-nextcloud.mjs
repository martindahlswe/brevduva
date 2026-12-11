// A small Nextcloud for the side-by-side run (phase 2 step 11), one for each service, the same in both: its status, the
// login flow (v2) and app passwords, the user's details, Files (WebDAV), Talk, Teams and the capabilities. Calendars and
// contacts go on to the test stack's Radicale, as that service's Radicale user (its answers name Radicale's own paths,
// which come back here and go on too). What the services wrote (files, chat messages, calendar objects) is kept to compare.
import http from "node:http";

const USER = "anna";
const MODIFIED = "Mon, 07 Dec 2026 10:00:00 GMT";

export async function fakeNextcloud(port, davUser, radicale) {
  const base = `http://127.0.0.1:${port}`;
  const s = {
    passwords: new Set(["pasted-pw-1"]),
    flow: null,
    flows: 0,
    apps: 0,
    evil: false,
    made: 0,
    files: new Map([
      ["", { dir: true }], ["Documents", { dir: true }], ["Photos", { dir: true }], ["Documents/Arkiv", { dir: true }],
      ["file10.txt", { content: Buffer.from("tio\n"), type: "text/plain" }], ["File2.txt", { content: Buffer.from("två\n"), type: "text/plain" }],
      ["file1.txt", { content: Buffer.from("ett\n"), type: "text/plain" }], ["Äpple.pdf", { content: Buffer.from("%PDF-1.4\n"), type: "application/pdf" }],
      ["Documents/Möte 2026.txt", { content: Buffer.from("Agenda\n"), type: "text/plain" }], ["Documents/kvitto.pdf", { content: Buffer.from("finns redan"), type: "application/pdf" }],
    ]),
    rooms: [
      { token: "gen12345", type: 2, name: "general", displayName: "Allmänt", readOnly: 0, lastActivity: 100, participantType: 1, canDeleteConversation: true, hasPassword: false, lobbyState: 0, lobbyTimer: 0, objectType: "" },
      { token: "team5678", type: 3, name: "team", displayName: "Teamet", readOnly: 0, lastActivity: 200, participantType: 3, canDeleteConversation: false, hasPassword: true, lobbyState: 1, lobbyTimer: 1900000000, objectType: "" },
      { token: "read0000", type: 2, name: "read", displayName: "Bara läsa", readOnly: 1, lastActivity: 300, participantType: 3, canDeleteConversation: false, hasPassword: false, lobbyState: 0, lobbyTimer: 0, objectType: "" },
      { token: "chgl1234", type: 4, name: "changelog", displayName: "Talk updates", readOnly: 0, lastActivity: 400, participantType: 3, canDeleteConversation: false, hasPassword: false, lobbyState: 0, lobbyTimer: 0, objectType: "" },
    ],
    written: [],
  };
  const authed = (req) => {
    const m = /^Basic (.+)$/.exec(req.headers.authorization ?? "");
    if (!m) return false;
    const [u, ...p] = Buffer.from(m[1], "base64").toString("utf8").split(":");
    return u === USER && s.passwords.has(p.join(":"));
  };
  const reply = (res, status, body, headers = {}) => {
    res.writeHead(status, headers);
    res.end(body);
  };
  const json = (res, status, v) => reply(res, status, JSON.stringify(v), { "content-type": "application/json; charset=utf-8" });
  const ocs = (res, status, data, message = status < 300 ? "OK" : "") =>
    json(res, status, { ocs: { meta: { status: status < 300 ? "ok" : "failure", statuscode: status, message }, data } });
  const room = (t) => s.rooms.find((r) => r.token === t);

  async function files(req, res, rel, body) {
    const path = rel.split("/").filter(Boolean).map(decodeURIComponent).join("/");
    const f = s.files.get(path);
    if (req.method === "PROPFIND") {
      if (!f?.dir) return reply(res, 404, "");
      const href = (p, dir) => `/remote.php/dav/files/${USER}/${p.split("/").filter(Boolean).map(encodeURIComponent).join("/")}${dir && p ? "/" : ""}`;
      const entry = (p, x) => `<d:response><d:href>${href(p, x.dir)}</d:href><d:propstat><d:prop><d:getlastmodified>${MODIFIED}</d:getlastmodified>${
        x.dir ? "<d:resourcetype><d:collection/></d:resourcetype>" : `<d:resourcetype/><d:getcontentlength>${x.content.length}</d:getcontentlength><d:getcontenttype>${x.type}</d:getcontenttype>`
      }</d:prop><d:status>HTTP/1.1 200 OK</d:status></d:propstat></d:response>`;
      const kids = [...s.files].filter(([p]) => p && p.split("/").slice(0, -1).join("/") === path);
      return reply(res, 207, `<?xml version="1.0"?><d:multistatus xmlns:d="DAV:">${entry(path, f)}${kids.map(([p, x]) => entry(p, x)).join("")}</d:multistatus>`,
        { "content-type": "application/xml; charset=utf-8" });
    }
    if (req.method === "GET") {
      if (!f || f.dir) return reply(res, 404, "");
      return reply(res, 200, f.content, { "content-type": f.type, "content-length": String(f.content.length) });
    }
    if (req.method === "PUT") {
      if (f && req.headers["if-none-match"] === "*") return reply(res, 412, "");
      if (!s.files.get(path.split("/").slice(0, -1).join("/"))?.dir) return reply(res, 409, "");
      s.files.set(path, { content: body, type: req.headers["content-type"] ?? "" });
      s.written.push({ file: path, type: req.headers["content-type"], size: body.length });
      return reply(res, 201, "");
    }
    return reply(res, 405, "");
  }

  /** Calendars and contacts: on to Radicale, as this service's Radicale user. */
  async function dav(req, res, path, search, body) {
    if (req.method === "PUT" && /\.ics$/.test(path)) {
      // a new task or event: kept without what is new each time (its UID, when it was made, the message's number)
      const text = body.toString("utf8").replace(/\r\n /g, "").replace(/^(UID|DTSTAMP|CREATED):.*$/gm, "$1:(new)")
        .replace(/message=\d+/g, "message=(id)").replace(/127\.0\.0\.1:1860\d/g, "(nextcloud)");
      s.written.push({ ics: path.replace(/[^/]+$/, "(new).ics"), ifNoneMatch: req.headers["if-none-match"], text });
    }
    const headers = { authorization: `Basic ${Buffer.from(`${davUser}:test`).toString("base64")}` };
    for (const k of ["depth", "content-type", "if-none-match", "if-match", "prefer"]) if (req.headers[k]) headers[k] = req.headers[k];
    const r = await fetch(`${radicale}${path}${search}`, { method: req.method, headers, body: ["GET", "HEAD"].includes(req.method) ? undefined : body });
    const out = {};
    for (const k of ["content-type", "etag"]) if (r.headers.get(k)) out[k] = r.headers.get(k);
    reply(res, r.status, Buffer.from(await r.arrayBuffer()), out);
  }

  async function handle(req, res, body) {
    const u = new URL(req.url, base);
    const p = u.pathname;
    if (p === "/status.php") return json(res, 200, { installed: true, maintenance: false, needsDbUpgrade: false, version: "31.0.0.0", productname: "Nextcloud" });
    if (p === "/index.php/login/v2" && req.method === "POST") {
      s.flows++;
      s.flow = { token: `flowtoken${s.flows}`, approved: false };
      const endpoint = s.evil ? "http://elsewhere.test/index.php/login/v2/poll" : `${base}/index.php/login/v2/poll`;
      return json(res, 200, { poll: { token: s.flow.token, endpoint }, login: `${base}/index.php/login/v2/flow/${s.flow.token}` });
    }
    if (p === "/index.php/login/v2/poll" && req.method === "POST") {
      const token = new URLSearchParams(body.toString("utf8")).get("token");
      if (!s.flow || s.flow.token !== token || !s.flow.approved) return reply(res, 404, "");
      s.flow = null;
      const pw = `app-pw-${++s.apps}`;
      s.passwords.add(pw);
      return json(res, 200, { server: base, loginName: USER, appPassword: pw });
    }
    // everything else is the user's
    if (!authed(req)) return ocs(res, 401, [], "Current user is not logged in");
    if (p === "/ocs/v2.php/cloud/user") return ocs(res, 200, { id: USER, displayname: "Anna Ek", email: " Anna@Example.TEST " });
    if (p === "/ocs/v2.php/core/apppassword" && req.method === "DELETE") {
      const pw = Buffer.from(req.headers.authorization.slice(6), "base64").toString("utf8").split(":").slice(1).join(":");
      s.passwords.delete(pw);
      s.written.push({ revoked: pw });
      return ocs(res, 200, []);
    }
    if (p === "/ocs/v1.php/cloud/capabilities") {
      return ocs(res, 200, { version: { major: 31 }, capabilities: { spreed: {
        features: ["conversation-creation-password", "webinary-lobby", "room-description", "dashboard-event-rooms"],
        config: { conversations: { "force-passwords": false, "description-length": 20 } } } } });
    }
    const files_ = `/remote.php/dav/files/${USER}`;
    if (p === files_ || p.startsWith(`${files_}/`)) return files(req, res, p.slice(files_.length), body);
    for (const [from, to] of [[`/remote.php/dav/calendars/${USER}/`, `/${davUser}/`], [`/remote.php/dav/addressbooks/users/${USER}/`, `/${davUser}/`], ["/remote.php/dav/", "/"]]) {
      if (p.startsWith(from)) return dav(req, res, to + p.slice(from.length), u.search, body);
    }
    if (p === "/remote.php/dav") return dav(req, res, "/", u.search, body);
    if (p.startsWith(`/${davUser}/`) || p.startsWith("/.well-known/")) return dav(req, res, p, u.search, body);
    // Talk
    const TALK = "/ocs/v2.php/apps/spreed/api/v4/room";
    const b = body.length ? JSON.parse(body.toString("utf8")) : {};
    if (p === TALK && req.method === "GET") return ocs(res, 200, s.rooms);
    if (p === TALK && req.method === "POST") {
      if (b.password !== undefined && b.password.length < 8) return ocs(res, 400, { message: "Password needs to be at least 8 characters long" });
      const r = { token: `meet000${++s.made}`, type: b.roomType, name: b.roomName, displayName: b.roomName, readOnly: 0, lastActivity: 0, participantType: 1,
        canDeleteConversation: true, hasPassword: !!b.password, lobbyState: 0, lobbyTimer: 0, objectType: b.objectType ?? "", objectId: b.objectId ?? "", description: "" };
      s.rooms.push(r);
      s.written.push({ room: { ...b } });
      return ocs(res, 201, r);
    }
    const m = /^\/ocs\/v2\.php\/apps\/spreed\/api\/v4\/room\/([^/]+)(\/.*)?$/.exec(p);
    if (m) {
      const r = room(m[1]);
      if (!r) return ocs(res, 404, []);
      const what = `${req.method} ${m[2] ?? ""}`;
      // as Talk does (checked against Talk 23): an event's room keeps the event's name
      if (what === "PUT " && r.objectType === "event") return ocs(res, 400, { error: "event" });
      if (req.method !== "GET") s.written.push({ talk: what, token: m[1], body: b }); // a read writes nothing
      if (what === "GET ") return ocs(res, 200, r);
      if (what === "PUT ") { r.displayName = r.name = b.roomName; return ocs(res, 200, []); }
      if (what === "DELETE ") { s.rooms = s.rooms.filter((x) => x !== r); return ocs(res, 200, []); }
      if (what === "POST /public") { r.type = 3; if (b.password) r.hasPassword = true; return ocs(res, 200, []); }
      if (what === "DELETE /public") { r.type = 2; return ocs(res, 200, []); }
      if (what === "PUT /password") {
        if (b.password && b.password.length < 8) return ocs(res, 400, { message: "Password needs to be at least 8 characters long" });
        r.hasPassword = !!b.password;
        return ocs(res, 200, []);
      }
      if (what === "PUT /webinar/lobby") { r.lobbyState = b.state; r.lobbyTimer = b.timer ?? 0; return ocs(res, 200, r); }
      if (what === "PUT /description") { r.description = b.description; return ocs(res, 200, []); }
      return ocs(res, 405, []);
    }
    const chat = /^\/ocs\/v2\.php\/apps\/spreed\/api\/v1\/chat\/([^/]+)$/.exec(p);
    if (chat && req.method === "POST") {
      s.written.push({ chat: decodeURIComponent(chat[1]), message: b.message.replace(/127\.0\.0\.1:1860\d/g, "(nextcloud)") });
      return ocs(res, 201, { id: 40 + s.written.length, message: b.message });
    }
    // Teams
    if (p === "/ocs/v2.php/apps/circles/circles") {
      return ocs(res, 200, [
        { id: "c1", displayName: "Styrelsen", config: 0, initiator: { status: "Member" }, description: "Möten varje månad" },
        { id: "c2", name: "user:anna", config: 2 },
        { id: "c3", displayName: "Inbjuden", config: 0, initiator: { status: "Invited" } },
        { id: "c4", displayName: "Alla", config: "0", description: 5 },
        { id: 7, displayName: "Utan id" },
      ]);
    }
    const team = /^\/ocs\/v2\.php\/apps\/circles\/circles\/([^/]+)\/members$/.exec(p);
    if (team && team[1] === "c1") {
      return ocs(res, 200, [
        { userId: "asa", userType: 1, displayName: "Åsa Berg", status: "Member" },
        { userId: "Bo@Example.test", userType: 4, displayName: "" },
        { userId: "admin", userType: 16, basedOn: { source: 2 }, displayName: "Admins" },
        { userId: "zed", userType: 1, displayName: "Zed", status: "Invited" },
        { userId: "nobody", userType: 1, displayName: "Ingen adress" },
        { userId: "x", userType: 99 },
      ]);
    }
    if (team) return ocs(res, 404, [], "Circle not found");
    return reply(res, 404, "");
  }

  const srv = http.createServer((req, res) => {
    const chunks = [];
    req.on("data", (c) => chunks.push(c));
    req.on("end", () => handle(req, res, Buffer.concat(chunks)).catch((e) => reply(res, 500, String(e?.stack ?? e))));
  });
  await new Promise((r) => srv.listen(port, "127.0.0.1", r));
  return {
    url: base,
    state: s,
    approve: () => { if (s.flow) s.flow.approved = true; },
    close: () => new Promise((r) => { srv.closeAllConnections?.(); srv.close(() => r()); }),
  };
}
