/**
 * Violations of a report-only CSP block nothing. RasterVeil sends no
 * report-only policy, but a CDN can add one to sampled responses
 * (Cloudflare's script monitor does), and Firefox logs its violations as
 * errors. The policy the app enforces is checked by production.spec.ts.
 */
export const REPORT_ONLY = /\(Report-Only policy\)|\[Report Only\]|The policy is report-only/;
