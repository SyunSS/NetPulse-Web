import assert from 'node:assert/strict';
import { randomUUID } from 'node:crypto';

const base = 'http://127.0.0.1:13000';
const keys = '/api/v2/mcp-keys';
const request = (path, token, method, body, extra) => fetch(base + path, {
  method,
  headers: {
    'Content-Type': 'application/json',
    Accept: 'application/json, text/event-stream',
    ...(token && {Authorization: `Bearer ${token}`}),
    ...extra,
  },
  body: JSON.stringify(body),
});

async function api(path, token, method, body) {
  const res = await request(path, token, method, body);
  assert.ok(res.ok, `${method} ${path}: ${res.status}`);
  if (res.status === 204) return;
  const response = await res.json();
  assert.ok('data' in response && !response.code, path);
  return response.data;
}

async function account(username) {
  const credentials = {username, password: 'Np7' + randomUUID()};
  await api('/api/auth/register', null, 'POST', credentials);
  return (await api('/api/auth/login', null, 'POST', credentials)).token;
}

const alice = await account('alice');
const bob = await account('bob');
const issue = (jwt, scope) => api(keys, jwt, 'POST', {name: 'ci-' + scope, scope});
const read = await issue(alice, 'read');
const execute = await issue(alice, 'execute');
const plans = await issue(bob, 'plans');
const listing = await api(keys, alice, 'GET');
assert.equal(listing.length, 2);
assert.ok(listing.every(k => !('token' in k) && !('token_hash' in k)));
assert.equal((await request(keys, plans.token, 'GET')).status, 401);
assert.equal((await request(`${keys}/${read.key.id}`, bob, 'DELETE')).status, 404);
assert.equal((await request('/mcp', alice, 'POST', {})).status, 401);
assert.equal((await request('/mcp', read.token, 'GET')).status, 405);
assert.equal((await request('/mcp', read.token, 'POST', {}, {Origin:'https://invalid.example'})).status, 403);

async function rpc(key, method, params) {
  const id = randomUUID();
  const res = await request('/mcp', key.token, 'POST', {jsonrpc:'2.0', id, method, params});
  assert.equal(res.status, 200);
  const reply = await res.json();
  assert.equal(reply.id, id);
  assert.equal(reply.jsonrpc, '2.0');
  assert.ok(reply.result, method);
  return reply.result;
}

const init = await rpc(read, 'initialize', {protocolVersion:'2025-06-18', capabilities:{}, clientInfo:{name:'ci',version:'1'}});
assert.equal(init.protocolVersion, '2025-06-18');
assert.ok(init.capabilities.tools);
assert.equal((await request('/mcp', read.token, 'POST', {jsonrpc:'2.0', method:'notifications/initialized'})).status, 202);
const names = async key => (await rpc(key, 'tools/list', {})).tools.map(tool => tool.name);
const readonly = await names(read);
assert.ok(readonly.includes('list_tasks') && !readonly.includes('create_task') && !readonly.includes('run_plan'));
assert.ok((await names(execute)).includes('create_task'));
assert.ok((await names(plans)).includes('run_plan'));
const call = (key, name, args) => rpc(key, 'tools/call', {name, arguments:args});
for (const name of ['list_tasks', 'list_plans', 'get_metrics']) {
  const data = await call(read, name, {});
  assert.equal(data.isError, false, name);
  JSON.parse(data.content[0].text);
}
const task = {task_type:'website', mode:'quick', targets:['http://127.0.0.1/']};
assert.equal((await call(read, 'create_task', task)).isError, true);
assert.equal((await call(execute, 'run_plan', {plan_id:'pln_test'})).isError, true);
const created = await call(execute, 'create_task', task);
assert.equal(created.isError, false);
const {task_id} = JSON.parse(created.content[0].text).task;
assert.ok(task_id);
assert.equal((await call(read, 'get_task', {task_id})).isError, false);
assert.equal((await call(plans, 'get_task', {task_id})).isError, true);
await api(`${keys}/${read.key.id}`, alice, 'DELETE');
assert.equal((await request('/mcp', read.token, 'POST', {})).status, 401);
console.log('MCP: handshake, key lifecycle, permissions, task creation and user isolation passed');
