// GitHub pull requests in terminal text: full links, and the short references agents write
// ("billing-api#467", "octo/tools#12"). Pure (no Herdr calls), so tests run it under plain node.
// A short reference may be an issue or a word that only looks like a repo: the board asks GitHub
// about every one and keeps only real PRs.

const PR_URL = /https:\/\/github\.com\/([A-Za-z0-9_.-]+)\/([A-Za-z0-9_.-]+)\/pull\/(\d+)/g;
const OWNER_REF = /(?<![\w./-])([A-Za-z0-9][A-Za-z0-9-]*)\/([A-Za-z0-9][A-Za-z0-9_.-]*)#(\d+)\b/g;
const REPO_REF = /(?<![\w./#-])([A-Za-z0-9][A-Za-z0-9_.-]*[A-Za-z0-9])#(\d+)\b/g;
const BOX = /[│┃║╎╏▏▕]/g;
// Words that come before a number but are no repo.
const NOT_REPOS = new Set(["pr", "prs", "pull", "issue", "issues", "ticket", "item", "step", "round", "no", "nr", "number", "line", "page", "id", "run", "job", "build", "commit", "version", "v"]);

const url = (owner, name, n) => `https://github.com/${owner}/${name}/pull/${Number(n)}`;

// Agents' TUIs wrap long lines themselves: a link that runs to the end of a full-width line
// continues at the start of the next.
function unwrap(text) {
  const lines = String(text ?? "").split("\n").map((l) => l.replace(BOX, " ").trimEnd());
  const width = Math.max(0, ...lines.map((l) => l.length));
  const joined = [];
  let acc = "";
  for (const l of lines) {
    acc = acc ? acc + l.trimStart() : l;
    if (!(l.length >= width - 2 && /https?:\/\/\S*$/.test(l))) { joined.push(acc); acc = ""; }
  }
  if (acc) joined.push(acc);
  return joined.join("\n");
}

// Full PR links only.
export function prUrls(text) {
  const found = new Set();
  for (const m of unwrap(text).matchAll(PR_URL)) found.add(url(m[1], m[2], m[3]));
  return [...found];
}

// The PRs this terminal opened: `gh pr create` prints the new PR's link on a line of its own. A link
// alone on a line, up to 250 lines after a `gh pr create` (a long --body comes in between), counts;
// a "READY <url>" or a mention in a sentence doesn't, so an orchestrator relaying links isn't taken
// for their creator.
export function createdLinks(text) {
  const lines = String(text ?? "").split("\n").map((l) => l.replace(BOX, " ").trim());
  const found = new Set();
  let since = -1;
  lines.forEach((l, i) => {
    if (/\bgh\s+pr\s+create\b/.test(l)) since = i;
    const m = since >= 0 && i - since <= 250 ? /^https:\/\/github\.com\/([A-Za-z0-9_.-]+)\/([A-Za-z0-9_.-]+)\/pull\/(\d+)$/.exec(l) : null;
    if (m) { found.add(url(m[1], m[2], m[3])); since = -1; }
  });
  return [...found];
}

// Full links, "owner/repo#n", and "repo#n" for each of `owners` (the owners of the repos the space
// works in). Candidates, to check with GitHub.
export function prRefs(text, owners = []) {
  const flat = unwrap(text);
  const found = new Set(prUrls(flat));
  const withoutLinks = flat.replace(/https?:\/\/\S+/g, " ");
  for (const m of withoutLinks.matchAll(OWNER_REF)) found.add(url(m[1], m[2], m[3]));
  const withoutOwned = withoutLinks.replace(OWNER_REF, " ");
  for (const m of withoutOwned.matchAll(REPO_REF)) {
    if (NOT_REPOS.has(m[1].toLowerCase()) || /^\d+$/.test(m[1])) continue;
    for (const owner of owners) found.add(url(owner, m[1], m[2]));
  }
  return [...found];
}

// Rows from Herdr's own terminal view (terminalRows) as text: a row the program wrapped joins the next
// one without a line break, so a link split over rows comes out whole. An empty cell is a space.
export function rowsText(rows) {
  let out = "";
  for (const r of rows ?? []) {
    const line = (r.cells ?? []).map((c) => c.text || " ").join("");
    out += r.wrapped ? line : `${line.trimEnd()}\n`;
  }
  return out;
}
