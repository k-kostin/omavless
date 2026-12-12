// SPDX-License-Identifier: MIT
// Real QML Service and Process composition with an isolated synthetic launcher.
const assert = require('node:assert/strict');
const fs = require('node:fs');
const os = require('node:os');
const path = require('node:path');
const {spawnSync} = require('node:child_process');

const runner = (process.env.PATH || '').split(path.delimiter).flatMap(dir =>
  ['qs','quickshell'].map(name=>path.resolve(dir,name))).find(file=>{
    try { fs.accessSync(file,fs.constants.X_OK);return fs.statSync(file).isFile(); }
    catch (_) { return false; }
  });
if (!runner) {
  console.log('SKIP native flows QML (Quickshell unavailable)');
  process.exit(0);
}

const fixture = fs.mkdtempSync(path.join(os.tmpdir(),'omavless-native-flows-'));
try {
  const dirs = {};
  for (const name of ['home','cache','config','data','state','runtime','plugin','bin']) {
    dirs[name] = path.join(fixture,name);
    fs.mkdirSync(dirs[name],{mode:0o700});
  }
  const plugin=path.resolve(__dirname,'../plugin');
  const graph=['Service.qml','NativeBatchOperations.qml','NativeImport.qml','NativeProfiles.qml','NativeSubscriptions.qml',
    'NativeStatistics.qml','NativeDiagnostics.qml','NativeTrafficMonitor.qml','NativePingMonitor.qml',
    'NativeSnapshot.js','NativePresentation.js','SubscriptionUsage.js'];
  for(const name of graph) {
    const from=path.join(plugin,name),to=path.join(dirs.plugin,name);
    // Service resolves ../backend.sh from its own URL. Keep that URL under
    // the fixture by copying just the source entry, byte for byte.
    if(name==='Service.qml') {
      const source=fs.readFileSync(from,'utf8');
      assert.doesNotMatch(source,/watch-plugin-removal|plugin watch-removal/,
        'the installed removal watcher belongs to the Panel instance, outside this fixture');
      fs.writeFileSync(to,source,{mode:0o600});
    } else fs.symlinkSync(from,to);
  }
  fs.symlinkSync('/bin/bash',path.join(dirs.bin,'bash'));
  const backend=path.join(fixture,'backend.sh');
  const trace=path.join(fixture,'trace.jsonl');
  fs.writeFileSync(backend,'exec "$OVT_NATIVE_FLOW_NODE" "$OVT_NATIVE_FLOW_SCRIPT" "$@"\n',{mode:0o600});
  const config=path.join(fixture,'shell.qml');
  fs.copyFileSync(path.join(__dirname,'native-flows/shell.qml'),config);
  const run=spawnSync(runner,['-p',config,'--no-color'],{
    encoding:'utf8',timeout:11000,stdio:['ignore','pipe','pipe'],
    env:{PATH:dirs.bin,HOME:dirs.home,XDG_CACHE_HOME:dirs.cache,XDG_CONFIG_HOME:dirs.config,
      LANG:'C.UTF-8',XDG_DATA_HOME:dirs.data,XDG_STATE_HOME:dirs.state,XDG_RUNTIME_DIR:dirs.runtime,TMPDIR:fixture,
      QT_QPA_PLATFORM:'offscreen',QML_DISABLE_DISK_CACHE:'1',
      DBUS_SESSION_BUS_ADDRESS:'disabled:',DBUS_SYSTEM_BUS_ADDRESS:'disabled:',
      OVT_NATIVE_FLOW_NODE:process.execPath,OVT_NATIVE_FLOW_BACKEND:backend,OVT_NATIVE_FLOW_TRACE:trace,
      OVT_NATIVE_FLOW_SCRIPT:path.join(__dirname,'native-flows/backend.mjs')}
  });
  const output=(run.stdout||'')+(run.stderr||'');
  assert.ifError(run.error);
  if(run.status!==0&&fs.existsSync(trace)) {
    const commands=fs.readFileSync(trace,'utf8').trim().split('\n').map(line=>JSON.parse(line).command);
    console.error('fixture commands',commands.join(' '));
  }
  assert.equal(run.status,0,output.split('\n').slice(-24).join('\n'));
  assert.match(output,/OMAVLESS_NATIVE_FLOWS_PASS/);
  assert.doesNotMatch(output,/OMAVLESS_NATIVE_FLOWS_FAIL|TypeError|ReferenceError|Cannot assign|failed to load/i);
  for(const privateInput of ['synthetic-private-profile','synthetic-export-content','/synthetic/destination'])
    assert(!output.includes(privateInput));
  const events=fs.readFileSync(trace,'utf8').trim().split('\n').map(line=>JSON.parse(line));
  const select=name=>events.filter(event=>event.command===name);
  assert.equal(select('cleanup-runtime').length,1);
  assert.equal(select('watch-plugin-removal').length,0);
  assert.equal(select('native-import-preview').length,3);
  assert.deepEqual(select('native-import-path'),[{command:'native-import-path',args:[],input:'/synthetic/profile.txt'}]);
  assert.equal(select('native-import-clipboard').length,1);
  const imports=select('native-profile-import');
  assert.equal(imports.length,2);
  assert.deepEqual(imports[0],imports[1]);
  assert(imports.every(event=>!event.args.some(arg=>arg.includes('synthetic-private-profile'))));
  assert.equal(select('native-startup-capabilities').length,3);
  const batch=select('native-subscriptions-refresh-selected');
  assert.equal(batch.length,2);
  assert.deepEqual(select('native-operation-cancel'),[{command:'native-operation-cancel',args:batch[1].args.slice(0,2)}]);
  assert.deepEqual(select('native-profile-file'),[{command:'native-profile-file',args:['demo-personal']}]);
  assert.deepEqual(select('native-export-write'),[{command:'native-export-write',args:[],
    input:'/synthetic/destination\nsynthetic-export-content'}]);
  const connects=select('native-connect'),stops=select('native-disconnect');
  assert.equal(connects.length,1);assert.equal(stops.length,1);
  assert.equal(stops[0].args[3],connects[0].args[2]);
  console.log('native flows QML: cold refusal, three private preview routes, exact import retry, selected batch and cancellation, private export, targeted Stop and Unknown passed');
} finally {
  fs.rmSync(fixture,{recursive:true,force:true});
}
