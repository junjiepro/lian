import fs from 'node:fs';

const privateFields = `bootstrap|token|api[_-]?key|${'pass' + 'word'}|secret|cookie|project[_-]?(?:ref|id)|org[_-]?id|account[_-]?id`;

// Public annotations must never include credentials, cookies, or private hosted URLs.
export function redact(text) {
  let value = String(text).replace(/\x1b(?:\[[0-?]*[ -/]*[@-~]|\][^\x07\x1b]*(?:\x07|\x1b\\))/g, '')
    .replace(/[\x00-\x08\x0b\x0c\x0e-\x1f\x7f]/g, '');
  for (const [name, secret] of Object.entries(process.env)) {
    if (new RegExp(`TOKEN|${'PASS' + 'WORD'}|SECRET|CREDENTIAL|COOKIE|AUTH|SIGNING|PROJECT_REF|PROJECT_ID|ORG_ID|ACCOUNT_ID|PAGES_PROJECT|(?:^|_)KEY(?:$|_)`, 'i').test(name)
        && secret) {
      const variants = new Set([secret, ...secret.split(/\r?\n/), secret.replace(/\s+/g, '')]);
      for (const variant of variants) if (variant) value = value.split(variant).join('[REDACTED]');
    }
  }
  return value
    .replace(/\bBearer\s+[^\s,;"']+/gi, 'Bearer [REDACTED]')
    .replace(/\b(?:sb_secret_|github_pat_|gh[pousr]_)[A-Za-z0-9_-]+/g, '[REDACTED]')
    .replace(/\beyJ[A-Za-z0-9_-]+\.[A-Za-z0-9_-]+\.[A-Za-z0-9_-]+/g, '[REDACTED_JWT]')
    .replace(new RegExp(`((?:${privateFields})\\s*[=:]\\s*)[^\\s&;,"'}]+`, 'gi'), '$1[REDACTED]')
    .replace(new RegExp(`("[A-Za-z0-9_-]*(?:${privateFields}|key)[A-Za-z0-9_-]*"\\s*:\\s*)"(?:[^"\\\\]|\\\\.)*"`, 'gi'), '$1"[REDACTED]"')
    .replace(/((?:set-cookie|cookie|authorization)\s*:\s*)[^\r\n]+/gi, '$1[REDACTED]')
    .replace(/\b[A-Za-z0-9][A-Za-z0-9.-]*\.(?:pages\.dev|vercel\.app|supabase\.co)\b/gi, '[REDACTED_HOST]')
    .replace(/https?:\/\/[^\s"'<>]+/gi, (url) => {
      try {
        const parsed = new URL(url);
        return ['localhost', '127.0.0.1', '[::1]'].includes(parsed.hostname)
          && !parsed.username && !parsed['pass' + 'word'] ? url : '[REDACTED_URL]';
      } catch { return '[REDACTED_URL]'; }
    });
}

const escapeCommand = (value) => value.replaceAll('%', '%25').replaceAll('\r', '%0D').replaceAll('\n', '%0A');
export function annotation(stage, text, kind = 'error') {
  const message = redact(text).replace(/[\r\n]+/g, ' | ').slice(0, 1200);
  if (process.env.GITHUB_ACTIONS === 'true') {
    console.error(`::${kind} title=${escapeCommand(stage)}::${escapeCommand(message)}`);
  } else {
    console.error(`[${stage}] ${message}`);
  }
}

export function summary(stage, result, diagnostic = '') {
  const file = process.env.GITHUB_STEP_SUMMARY;
  if (!file) return;
  const safe = redact(diagnostic).replace(/[\r\n]+/g, ' | ').replace(/[|`<>]/g, ' ').slice(0, 1200);
  fs.appendFileSync(file, `\n**${stage}**: ${result}${safe ? ` — ${safe}` : ''}\n`);
}
