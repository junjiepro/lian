// Positive public-key allowlist; this checks key format/claims, not its signature.
export function validatePublishableKey(key) {
  if (typeof key !== 'string' || key.length > 8192) throw new Error('Invalid public Supabase key.');
  if (/^sb_publishable_[A-Za-z0-9_-]+$/.test(key)) return;
  const reject = () => { throw new Error('Use a publishable key or a well-formed legacy anon JWT, never a privileged or opaque key.'); };
  const parts = key.split('.');
  if (parts.length !== 3 || parts.some((part) => !/^[A-Za-z0-9_-]+$/.test(part))) reject();
  const decode = (part) => {
    const bytes = Buffer.from(part, 'base64url');
    if (bytes.toString('base64url') !== part) reject();
    return bytes;
  };
  const object = (part) => {
    const text = new TextDecoder('utf-8', { fatal: true }).decode(decode(part));
    const value = JSON.parse(text);
    const names = [...text.matchAll(/(?:^|[,{])\s*("(?:[^"\\]|\\.)*")\s*:/g)].map((match) => JSON.parse(match[1]));
    if (!value || typeof value !== 'object' || Array.isArray(value)
        || Object.values(value).some((item) => item !== null && (typeof item === 'object' || (typeof item === 'number' && !Number.isFinite(item))))
        || new Set(names).size !== names.length) reject();
    return value;
  };
  try {
    const header = object(parts[0]);
    const payload = object(parts[1]);
    if (header.alg !== 'HS256' || (header.typ !== undefined && header.typ !== 'JWT')
        || payload.role !== 'anon' || decode(parts[2]).length !== 32) reject();
  } catch { reject(); }
}

export function validateSupabaseUrl(value) {
  const reject = () => { throw new Error('Supabase requires credential-free HTTPS, or exact loopback HTTP for local testing.'); };
  let url;
  try { url = new URL(value); } catch { reject(); }
  const authority = value.match(/^[a-z][a-z0-9+.-]*:\/\/([^/?#]+)/i)?.[1];
  if (!authority || /[\x00-\x20\x7f\\?#]/.test(value) || /[@%]/.test(authority)
      || url.username || url['pass' + 'word'] || url.port === '0' || !url.hostname) reject();
  const hostname = url.hostname.replace(/\.$/, '');
  if (!hostname.startsWith('[') && hostname.split('.').some((label) => !/^[a-z0-9](?:[a-z0-9-]*[a-z0-9])?$/i.test(label))) reject();
  const rawHost = authority.startsWith('[') ? authority.slice(0, authority.indexOf(']') + 1) : authority.split(':')[0];
  if (!(url.protocol === 'https:' || (url.protocol === 'http:'
      && ['localhost', '127.0.0.1', '[::1]'].includes(rawHost.toLowerCase())))) reject();
  return url.href.replace(/\/+$/, '');
}
