import {readFileSync, mkdtempSync, rmSync} from 'node:fs';
import {createServer} from 'node:net';
import assert from 'node:assert/strict';
const page = readFileSync('rust/loopflow-definitions/src/builtins/page/runtime.js', 'utf8');
const fn = page.slice(page.indexOf('function serverErrorLine'), page.indexOf('function connectLoopback'));
const display = Function(fn+'return serverErrorLine;')();
const tmp = mkdtempSync('/tmp/lf-err-');
const socket = tmp+'/server';
const spec = {server: {socket, revision:64,min_revision:64}};
const hook = readFileSync('rust/loopflow-execution/src/harness/server_connection.js','utf8');
const {machineServer} = await import('data:text/javascript;base64,' + Buffer.from(hook + '\nconst spec = '+JSON.stringify(spec)+';export {machineServer};').toString('base64'));
let frame;
const server = createServer(c=>c.once('data', ()=>c.end(JSON.stringify(frame)+'\n')));
await new Promise(resolve=>server.listen(socket,resolve));
try {
  const example = JSON.parse(readFileSync('rust/loopflow-execution/tests/fixtures/dto/server/error_outcome_unknown.json'));
  for (const [data, line] of [[example, example.sentence+' database is locked'], [{sentence:'Read',machine:'EIO'},'Read: EIO'],[{sentence:null,machine:'EIO'},'EIO'],[{sentence:'Read.',machine:null},'Read.'],[{sentence:null,machine:null},'Cannot read the server error.'],[{sentence:'Only one key'},'Cannot read the server error.']]) {
    frame = {type:'error',code:'invalid',...data};
    assert(display(data).startsWith(line));
    const logs=[];
    await machineServer({}, msg=>logs.push(msg)).boundary('stop',null);
    assert(logs[0].includes(line),logs[0]);
  }
  console.log('Page and recording hook rendered six error cases each.');
} finally {
  await new Promise(resolve=>server.close(resolve));
  rmSync(tmp,{recursive:true});
}
