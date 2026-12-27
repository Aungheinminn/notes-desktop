/** Stands in for Google and the Notenest backend, so signing in and syncing can be tried without either. */
import { createServer } from "node:http";

const json = (res, status, body) => {
  res.writeHead(status, { "Content-Type": "application/json" });
  res.end(body === undefined ? undefined : JSON.stringify(body));
};

export async function startServer() {
  const state = { access: null, seq: 0, notes: new Map(), folders: new Map(), labels: new Map(), deleted: new Map(), settings: null, requests: [], browserVisits: 0 };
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

  const server = createServer(async (req, res) => {
    let body = "";
    for await (const chunk of req) body += chunk;
    const asked = new URL(req.url, url);
    const signedIn = req.headers.authorization === "Bearer session";
    switch (`${req.method} ${asked.pathname}`) {
      case "GET /google/auth": {
        state.browserVisits++;
        nonce = asked.searchParams.get("nonce");
        const back = new URL(asked.searchParams.get("redirect_uri"));
        back.searchParams.set("state", asked.searchParams.get("state"));
        back.searchParams.set("code", "test-code");
        res.writeHead(302, { Location: back.href });
        return res.end();
      }
      case "POST /google/token": {
        if (new URLSearchParams(body).get("code") !== "test-code") return json(res, 400, { error: "invalid_grant" });
        const claims = { aud: "test-client", nonce, name: "Mia Tan", email: "mia@example.com" };
        return json(res, 200, { id_token: `h.${Buffer.from(JSON.stringify(claims)).toString("base64url")}.s` });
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
    /** As if another device had synced this change. */
    change: (note, patch) => put(state.notes, note.uid, { ...note, ...patch, updatedAt: Date.now(), changedAt: Date.now() }),
  };
}
