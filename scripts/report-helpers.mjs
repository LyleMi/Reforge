const REPORT_DATA_OPEN = '<script id="reforge-report-data" type="application/json">';
const REPORT_DATA_CLOSE = "</script>";

export function normalizePath(path) {
  return path.replaceAll("\\", "/").replace(/^\.\//, "");
}

export function extractEmbeddedReport(html) {
  const payloadStart = html.indexOf(REPORT_DATA_OPEN);
  if (payloadStart === -1) {
    throw new Error("missing reforge-report-data JSON script");
  }
  const jsonStart = payloadStart + REPORT_DATA_OPEN.length;
  const jsonEnd = html.indexOf(REPORT_DATA_CLOSE, jsonStart);
  if (jsonEnd === -1) {
    throw new Error("unterminated reforge-report-data JSON script");
  }
  return JSON.parse(html.slice(jsonStart, jsonEnd));
}

export function collectReportPaths(report) {
  const paths = [];
  for (const issue of Array.isArray(report.issues) ? report.issues : []) {
    if (typeof issue.subject?.entity?.path === "string") {
      paths.push(issue.subject.entity.path);
    }
    for (const member of Array.isArray(issue.subject?.members) ? issue.subject.members : []) {
      if (typeof member?.path === "string") paths.push(member.path);
    }
    for (const evidence of Array.isArray(issue.evidence) ? issue.evidence : []) {
      for (const location of Array.isArray(evidence.locations) ? evidence.locations : []) {
        if (typeof location?.path === "string") paths.push(location.path);
      }
    }
  }
  return paths;
}
