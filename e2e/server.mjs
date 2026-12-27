/** Stands in for Google and the Notenest backend, so signing in and syncing can be tried without either. */
import { readFileSync } from "node:fs";
import { createServer } from "node:http";
import { createServer as createSecureServer } from "node:https";
import { gunzipSync } from "node:zlib";

const json = (res, status, body) => {
  res.writeHead(status, { "Content-Type": "application/json" });
  res.end(body === undefined ? undefined : JSON.stringify(body));
};

export async function startServer() {
  const state = { access: null, seq: 0, notes: new Map(), folders: new Map(), labels: new Map(), deleted: new Map(), settings: null, requests: [], browserVisits: 0, drive: new Map(), driveScopes: "" };
  const DRIVE_SCOPES = "https://www.googleapis.com/auth/drive.appdata https://www.googleapis.com/auth/drive.file";
  let nextFile = 0;
  let nonce = "";
  let url = "";

  const put = (map, key, item, at = "changedAt") => {
    if ((map.get(key)?.item[at] ?? -1) < item[at]) map.set(key, { seq: ++state.seq, item });
  };
  const since = (map, from) => [...map.values()].filter((v) => v.seq > from).map((v) => v.item);
  const user = () => ({ id: "u1", syncStatus: state.access });

  function sync(request) {
    state.requests.push(request);
    for (const d of request.deleted) {
      state[`${d.kind}s`].delete(d.uid);
      put(state.deleted, `${d.kind}:${d.uid}`, d, "deletedAt");
    }
    for (const kind of ["folders", "labels", "notes"]) {
      for (const item of request[kind]) {
        state.deleted.delete(`${kind.slice(0, -1)}:${item.uid}`);
        put(state[kind], item.uid, item);
      }
    }
    if (request.settings && request.settings.changedAt > (state.settings?.item.changedAt ?? 0)) state.settings = { seq: ++state.seq, item: request.settings };
    return {
      cursor: state.seq, more: false, folders: since(state.folders, request.since), labels: since(state.labels, request.since), notes: since(state.notes, request.since),
      deleted: since(state.deleted, request.since), settings: state.settings?.seq > request.since ? state.settings.item : null,
    };
  }

  /** Google Drive's files, hidden ones and My Drive alike, newest first when listed. */
  function drive(req, asked, body, res) {
    if (req.headers.authorization !== "Bearer drive-access") return json(res, 401, {});
    const id = asked.pathname.split("/files")[1].slice(1);
    const query = asked.searchParams;
    const file = state.drive.get(id);
    if (req.method === "GET" && !id) {
      const name = query.get("q").split("'")[1];
      return json(res, 200, { files: [...state.drive].filter(([, f]) => f.name === name && f.parent === "appDataFolder").map(([key]) => ({ id: key })).reverse() });
    }
    if (id && !file) return json(res, 404, {});
    if (req.method === "GET") {
      if (!query.has("alt")) return json(res, 200, { trashed: file.trashed });
      res.writeHead(200);
      return res.end(file.bytes);
    }
    if (req.method === "DELETE") { state.drive.delete(id); return json(res, 204); }
    if (req.method === "POST") {
      const boundary = req.headers["content-type"].split("boundary=")[1];
      let metadata = boundary ? null : JSON.parse(body);
      let bytes = Buffer.alloc(0);
      if (boundary) {
        const head = body.indexOf("\r\n\r\n") + 4;
        const middle = body.indexOf(`\r\n--${boundary}`, head);
        metadata = JSON.parse(body.subarray(head, middle));
        bytes = body.subarray(body.indexOf("\r\n\r\n", middle) + 4, body.lastIndexOf(`\r\n--${boundary}--`));
      }
      const key = `g${++nextFile}`;
      state.drive.set(key, { name: metadata.name, parent: metadata.parents[0], bytes, trashed: false });
      return json(res, 200, { id: key });
    }
    if (asked.pathname.startsWith("/upload/")) file.bytes = body;
    else Object.assign(file, JSON.parse(body), query.has("addParents") ? { parent: query.get("addParents") } : {});
    return json(res, 200, { id });
  }

  const server = createServer(async (req, res) => {
    const chunks = [];
    for await (const chunk of req) chunks.push(chunk);
    const raw = Buffer.concat(chunks);
    const body = raw.toString();
    const asked = new URL(req.url, url);
    if (/^\/(upload\/)?drive\/v3\/files/.test(asked.pathname)) return drive(req, asked, raw, res);
    const signedIn = req.headers.authorization === "Bearer session";
    switch (`${req.method} ${asked.pathname}`) {
      case "GET /google/auth": {
        state.browserVisits++;
        nonce = asked.searchParams.get("nonce");
        state.driveScopes = asked.searchParams.get("scope").includes("drive.appdata") ? DRIVE_SCOPES : "";
        const back = new URL(asked.searchParams.get("redirect_uri"));
        back.searchParams.set("state", asked.searchParams.get("state"));
        back.searchParams.set("code", "test-code");
        res.writeHead(302, { Location: back.href });
        return res.end();
      }
      case "POST /google/token": {
        const form = new URLSearchParams(body);
        const access = { access_token: "drive-access", expires_in: 3599, scope: state.driveScopes };
        if (form.get("grant_type") === "refresh_token") return json(res, 200, access);
        if (form.get("code") !== "test-code") return json(res, 400, { error: "invalid_grant" });
        const claims = { aud: "test-client", nonce, name: "Mia Tan", email: "mia@example.com" };
        return json(res, 200, { ...access, refresh_token: "drive-refresh", id_token: `h.${Buffer.from(JSON.stringify(claims)).toString("base64url")}.s` });
      }
      case "POST /api/auth/google": {
        if (JSON.parse(body).mode === "requestSync") state.access ??= "requested";
        if (!state.access) return json(res, 404, { error: "unknown_user" });
        return json(res, 200, { token: "session", expiresAt: new Date(Date.now() + 86_400_000).toISOString(), user: user() });
      }
      case "GET /api/me": return signedIn ? json(res, 200, user()) : json(res, 401, { error: "unauthorized" });
      case "DELETE /api/me": state.access = null; return json(res, 204);
      case "POST /api/sync":
        if (!signedIn) return json(res, 401, { error: "unauthorized" });
        return state.access === "approved" ? json(res, 200, sync(JSON.parse(body))) : json(res, 403, { error: "sync_not_allowed" });
      default: return json(res, 404, { error: "not_found" });
    }
  });
  await new Promise((resolve) => server.listen(0, "127.0.0.1", resolve));
  url = `http://127.0.0.1:${server.address().port}`;
  return {
    url, state,
    note: (title) => [...state.notes.values()].map((v) => v.item).find((n) => n.body.startsWith(title)),
    /** A backup file's contents, unpacked. */
    backup: (name) => {
      const file = [...state.drive.values()].findLast((f) => f.name === name);
      return file && JSON.parse(name.endsWith(".gz") ? gunzipSync(file.bytes) : file.bytes);
    },
    /** What My Drive shows, by path. */
    myDrive: () => {
      const path = (f) => (f.parent === "root" ? f.name : `${path(state.drive.get(f.parent))}/${f.name}`);
      return Object.fromEntries([...state.drive.values()].filter((f) => f.parent !== "appDataFolder" && f.name.endsWith(".txt") && !f.trashed).map((f) => [path(f), f.bytes.toString()]));
    },
    /** As if another device had synced this change. */
    change: (note, patch) => put(state.notes, note.uid, { ...note, ...patch, updatedAt: Date.now(), changedAt: Date.now() }),
  };
}

/** Stands in for the release page. It has nothing new until `release` is called. */
export async function startUpdates(certificate, setup) {
  let version = null;
  const server = createSecureServer({ pfx: readFileSync(certificate), passphrase: "test" }, (req, res) => {
    if (req.url === "/setup.exe") {
      const file = readFileSync(setup);
      res.writeHead(200, { "Content-Length": file.length });
      return res.end(file);
    }
    if (!version) return json(res, 204);
    json(res, 200, { version, platforms: { "windows-x86_64": { signature: readFileSync(`${setup}.sig`, "utf8"), url: `https://localhost:${server.address().port}/setup.exe` } } });
  });
  await new Promise((resolve) => server.listen(0, "localhost", resolve));
  return { url: `https://localhost:${server.address().port}/latest.json`, release: (v) => { version = v; } };
}
