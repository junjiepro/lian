export function parseTag(tag) {
  const match = typeof tag === 'string' && tag.match(/^v(0|[1-9]\d*)\.(0|[1-9]\d*)\.(0|[1-9]\d*)(?:-([0-9A-Za-z-]+(?:\.[0-9A-Za-z-]+)*))?(?:\+[0-9A-Za-z-]+(?:\.[0-9A-Za-z-]+)*)?$/);
  if (!match || match[4]?.split('.').some((part) => /^0\d+$/.test(part))) {
    throw new Error('Expected a v-prefixed semantic version with valid prerelease identifiers.');
  }
  return { tag, version: tag.slice(1), prerelease: Boolean(match[4]) };
}
