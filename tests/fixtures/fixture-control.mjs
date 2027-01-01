const sleep = (milliseconds) => new Promise((resolvePromise) => setTimeout(resolvePromise, milliseconds));

export function createControlClient(baseUrl) {
  async function control(path, options = {}) {
    const headers = options.body === undefined ? undefined : { 'content-type': 'application/json' };
    const response = await fetch(`${baseUrl}${path}`, {
      method: options.method ?? 'GET',
      headers,
      body: options.body === undefined ? undefined : JSON.stringify(options.body),
    });
    const text = await response.text();
    let value = null;
    try {
      value = text === '' ? null : JSON.parse(text);
    } catch {
      value = null;
    }
    return { status: response.status, headers: response.headers, value, text };
  }

  async function reset() {
    const result = await control('/__control/reset', { method: 'POST', body: {} });
    if (result.status !== 200) throw new Error(`重置失败 status=${result.status}`);
  }

  async function requests(query = '') {
    const result = await control(`/__control/requests?limit=10000${query}`);
    if (result.status !== 200) throw new Error(`查询请求记录失败 status=${result.status}`);
    return result.value.requests;
  }

  async function waitForRecord(predicate, label, timeoutMs = 5000) {
    const deadline = Date.now() + timeoutMs;
    while (Date.now() < deadline) {
      const record = (await requests()).find(predicate);
      if (record && record.finishedAt !== null) return record;
      await sleep(20);
    }
    throw new Error(`等待超时: ${label}`);
  }

  return { control, reset, requests, waitForRecord };
}
