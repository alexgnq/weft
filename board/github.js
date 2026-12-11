// GitHub's GraphQL API: one query for every PR and branch the board follows, with an alias each.
// Pure (no Herdr calls), so tests run it under plain node. Values travel as variables, never in the
// query text, so a branch name can't change the query.

export const API = "https://api.github.com/graphql";

const FIELDS = "number url title state isDraft reviewDecision createdAt mergedAt closedAt headRefName "
  + "repository{nameWithOwner} commits(last:1){nodes{commit{statusCheckRollup{state}}}} "
  + "reviewThreads(first:100){nodes{isResolved}}";

// "https://github.com/o/r/pull/12" -> { owner, name, number }, else null.
export function parsePr(url) {
  const m = /^https:\/\/github\.com\/([A-Za-z0-9_.-]+)\/([A-Za-z0-9_.-]+)\/pull\/(\d+)$/.exec(url ?? "");
  return m ? { owner: m[1], name: m[2], number: Number(m[3]) } : null;
}

// A git remote url -> "owner/name" when it is on github.com, else null.
export function parseRemote(remote) {
  const m = /github\.com[:/]([A-Za-z0-9_.-]+)\/([A-Za-z0-9_.-]+?)(?:\.git)?\/?$/.exec((remote ?? "").trim());
  return m ? `${m[1]}/${m[2]}` : null;
}

// prs: urls; branches: [{ key, repo: "owner/name", branch }] -> { query, variables }, or null when empty.
export function buildQuery(prs, branches) {
  const decl = [], parts = [], variables = {};
  prs.forEach((url, i) => {
    const p = parsePr(url);
    if (!p) return;
    decl.push(`$o${i}:String!,$n${i}:String!,$x${i}:Int!`);
    Object.assign(variables, { [`o${i}`]: p.owner, [`n${i}`]: p.name, [`x${i}`]: p.number });
    parts.push(`p${i}:repository(owner:$o${i},name:$n${i}){pullRequest(number:$x${i}){${FIELDS}}}`);
  });
  branches.forEach((b, i) => {
    const [owner, name] = b.repo.split("/");
    decl.push(`$bo${i}:String!,$bn${i}:String!,$bb${i}:String!`);
    Object.assign(variables, { [`bo${i}`]: owner, [`bn${i}`]: name, [`bb${i}`]: b.branch });
    parts.push(`b${i}:repository(owner:$bo${i},name:$bn${i}){pullRequests(headRefName:$bb${i},first:1,orderBy:{field:CREATED_AT,direction:DESC}){nodes{${FIELDS}}}}`);
  });
  if (!parts.length) return null;
  return { query: `query(${decl.join(",")}){${parts.join(" ")}}`, variables };
}

// The response -> { info: { url: pr | null }, branchPr: { key: url | null } }. A PR or repo that doesn't
// exist (a misread url, no access) is null; GitHub still answers the rest of the query.
export function readResult(json, prs, branches) {
  const data = json?.data ?? {};
  const info = {}, branchPr = {};
  prs.forEach((url, i) => { info[url] = data[`p${i}`]?.pullRequest ?? null; });
  branches.forEach((b, i) => {
    const pr = data[`b${i}`]?.pullRequests?.nodes?.[0] ?? null;
    branchPr[b.key] = pr?.url ?? null;
    if (pr) info[pr.url] = pr;
  });
  return { info, branchPr };
}
