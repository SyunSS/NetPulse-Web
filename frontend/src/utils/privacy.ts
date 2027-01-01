export function maskTarget(target: string): string {
  try {
    const url = new URL(target)
    const hidden = url.pathname !== '/' || url.search.length > 0 || url.hash.length > 0
    return `${url.protocol}//${url.host}${hidden ? '（路径与查询已隐藏）' : ''}`
  } catch {
    return target
  }
}
