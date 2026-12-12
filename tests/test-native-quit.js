// SPDX-License-Identifier: MIT
const fs = require('node:fs'), vm = require('node:vm'), assert = require('node:assert/strict');
const service = fs.readFileSync(__dirname + '/../plugin/Service.qml', 'utf8');
const panel = fs.readFileSync(__dirname + '/../plugin/Panel.qml', 'utf8');
function context() {
  const c = vm.createContext({nativeCanAct:true,nativeCanStop:true,nativeRuntimeUnavailable:false,nativeEditorRunning:false,imports:{busy:false},
    nativeQuitFeedback:"native.quit.failed",nativeQuitPending:false,nativeQuitProcess:{running:false},_nativeOperationSerial:0,
    nativeSnapshot:{instanceId:'synthetic-instance',revision:7},nativeSnapshotFailed:false,nativeObservation:null,backendPath:'/synthetic/backend.sh'});
  const start=service.indexOf('  function quitNativeApplication('),end=service.indexOf('\n  }',start)+4;
  vm.runInContext(service.slice(start,end),c);return c;
}
let count=0; function test(name,f) {try{f();count++}catch(e){e.message=name+': '+e.message;throw e}}
test('exit is a fixed fenced command with no store data in argv',()=>{
  const c=context(); assert(c.quitNativeApplication());assert(c.nativeQuitProcess.running);
  assert(c.nativeQuitPending);
  assert.equal(c.nativeQuitFeedback,"");
  assert.equal(c.nativeQuitProcess.command.slice(0,5).join('|'),'bash|/synthetic/backend.sh|native-quit|synthetic-instance|7');
  assert.match(c.nativeQuitProcess.command[5],/^quit-[a-z0-9]+-1$/);
});
test('unsafe or busy UI cannot submit Quit',()=>{
  for(const [key,value] of [['nativeCanStop',false],['nativeEditorRunning',true],['nativeSnapshot',null]]){
    const c=context();c[key]=value;assert.equal(c.quitNativeApplication(),false);assert.equal(c.nativeQuitProcess.running,false);
  }
});
test('an active import refuses Quit',()=>{
  const c=context();c.imports.busy=true;
  assert.equal(c.quitNativeApplication(),false);assert.equal(c.nativeQuitProcess.running,false);
});
test('Quit uses independent observation when profile metadata is unavailable',()=>{
  for(const cached of [true,false]) {
    const c=context();c.nativeSnapshotFailed=true;
    c.nativeObservation={instanceId:'observed-instance',revision:9,availability:'observed'};
    if(!cached)c.nativeSnapshot=null;
    assert(c.quitNativeApplication());
    assert.equal(c.nativeQuitProcess.command.slice(3,5).join('|'),'observed-instance|9');
  }
});
test('asynchronous Process startup is sealed by the actual pending admission bindings',()=>{
  const c=context();c.nativeFactsCurrent=true;c.nativePending=null;
  c.nativeOwner=true;c.nativeSnapshotFailed=false;c.nativeActionRunning=false;c.nativeOutcomeUnknown=false;
  c.nativeObservation={manualRecoveryRequired:false};
  Object.defineProperty(c.nativeQuitProcess,'running',{get(){return false;},set(_value){}});
  for(const name of ['nativeQuitting','nativeCanAct','nativeCanStop']) {
    const match=service.match(new RegExp('readonly property bool '+name+': ([\\s\\S]*?)(?=\\n  (?:readonly )?property|\\n  function)'));
    assert(match);vm.runInContext('Object.defineProperty(this,"'+name+'",{get:function(){return ('+match[1].trim()+');}});',c);
  }
  assert(c.quitNativeApplication());assert.equal(c.nativeQuitProcess.running,false);
  assert.equal(c.nativeCanAct,false);assert.equal(c.quitNativeApplication(),false);
  assert.equal(c._nativeOperationSerial,1);
  c.nativeQuitPending=false;assert.equal(c.nativeCanAct,true);
  c.nativeOutcomeUnknown=true;assert.equal(c.nativePending,null);assert.equal(c.nativeCanAct,false);
});
test('explicit confirmed Quit remains available during recovery but not ordinary mutations',()=>{
  const c=context();c.nativeCanAct=false;
  c.nativeSnapshot.lastKnownActual='manualRecoveryRequired';
  assert(c.quitNativeApplication());
  assert.equal(c.nativeSnapshot.lastKnownActual,'manualRecoveryRequired');
  assert.match(panel,/id: nativeQuitSetting[\s\S]*?actionEnabled: vless.nativeCanStop/);
  const control=panel.match(/id: nativeRecoveryDisconnect\n([\s\S]*?)\n          \}/)[1];
  const recoveryStop=control.match(/readonly property bool recoveryStop: ([\s\S]*?)\n\s*text:/)[1];
  const root={nativeTransitionKind:'',nativeView:{state:'manualRecoveryRequired',connected:false}};
  assert.equal(vm.runInNewContext(recoveryStop,{root,vless:{nativeCanStop:true,nativeMetadataBusy:false}}),true);
});
test('quit blocks new UI actions and does not kill authorization on short timer',()=>{
  assert.match(service,/nativeCanAct: nativeFactsCurrent && !nativePending && !nativeQuitting/);
  assert.match(service,/nativeQuitting: nativeQuitPending \|\| nativeQuitProcess.running/);
  const quit=service.slice(service.indexOf('id: nativeQuitProcess'),service.indexOf('property var nativeSnapshot'));
  assert(!quit.includes('Timer {'));assert(!quit.includes('signal('));assert(!quit.includes('output.text'));
  assert.match(quit,/root.finishNativeQuit\(code\)/);
});
test('Quit exit distinguishes refusal from unknown and never resends',()=>{
  const start=service.indexOf('  function finishNativeQuit('),end=service.indexOf('\n  }',start)+4;
  for(const [code,feedback] of [[0,""],[75,"native.quit.busy"],[73,"native.quit.unknown"],[2,"native.quit.failed"]]) {
    const c=context();
    const previous={ instanceId:"synthetic-instance", revision:7, lastKnownActual:"connected" };
    c.nativeObservation={ availability:"observed" };
    c.nativeSnapshot=previous;
    c.nativeAvailabilityGeneration=2;
    c.nativeQuitPending=true;
    let status=0,observations=0;
    c.refreshAfterChange=()=>++status;
    c.refreshNativeObservation=()=>++observations;
    vm.runInContext(service.slice(start,end),c);
    c.finishNativeQuit(code);
    assert.equal(c.nativeQuitFeedback,feedback);
    assert.equal(c.nativeQuitPending,false);
    assert.equal(c.nativeQuitProcess.running,false);
    assert.equal(c._nativeOperationSerial,0);
    assert.equal(c.nativeSnapshot,previous);
    assert.equal(c.nativeSnapshot.lastKnownActual,"connected");
    assert.equal(c.nativeSnapshotFailed,code===73);
    assert.equal(c.nativeAvailabilityGeneration,code===73 ? 3 : 2);
    assert.equal(c.nativeObservation===null,code===73);
    assert.equal(status,code===73 ? 1 : 0);
    assert.equal(observations,code===0 ? 0 : 1);
  }
});
test('explicit settings confirmation is separate from ordinary panel close',()=>{
  assert.match(panel,/implicitHeight: settingContent.implicitHeight \+ Style.space\(16\)/);
  assert.match(panel,/nativeQuitSetting.focusTarget/);
  assert.match(panel,/id: nativeQuitSetting[\s\S]*onAction: root.quitConfirmation = true/);
  const dialog=panel.slice(panel.indexOf('id: quitDialog'),panel.indexOf('id: deleteDialog'));
  assert.match(dialog,/selectedIndex = 0/);assert.match(dialog,/onCanceled: root.quitConfirmation = false/);
  assert.match(dialog,/onConfirmed:[\s\S]*vless.quitNativeApplication\(\)/);
  assert.match(panel,/modalInputActive:[\s\S]*\|\| quitConfirmation/);
  const close=panel.slice(panel.indexOf('onOpenedChanged: {'),panel.indexOf('Connections {',panel.indexOf('onOpenedChanged: {')));
  assert(!close.includes('quitNativeApplication()'));
});
test('complete English/Russian fixed text, private input not a translation source',()=>{
  const i18n=vm.createContext({});vm.runInContext(fs.readFileSync(__dirname+'/../plugin/I18n.js','utf8'),i18n);
  for(const key of ['title','action','running','description','confirmation','failed','busy','unknown']) {
    for(const locale of ['en','ru']) {
      const text=i18n.translate('native.quit.'+key,locale,{});assert(text.length>0);assert(!text.includes('Missing translation'));
    }
  }
});
test('removal observer survives checkout loss even before QML owner discovery',()=>{
  const instance=panel.indexOf('objectName: "omavlessService"');
  const begin=panel.indexOf('    Component.onDestruction: {',instance);
  const end=panel.indexOf('\n    }',begin)+6;
  assert(instance>=0 && begin>instance && end>begin);
  const body=panel.slice(begin,end).replace('    Component.onDestruction:','');
  for(const discovered of [true,false]) {
    const calls=[];
    vm.runInNewContext(body,{nativeOwner:discovered,backendPath:'/removed/backend.sh',
      closeQr(){calls.push('closeQr');},Quickshell:{execDetached(args){calls.push(Array.from(args));}}});
    assert.equal(calls[0],'closeQr');
    assert.deepEqual(calls[1],['/bin/sh','-c','if [ -x /usr/bin/omavless ]; then exec /usr/bin/omavless plugin watch-removal; fi']);
    assert.equal(calls.length,discovered?2:3);
    if(!discovered)assert.deepEqual(calls[2],['bash','/removed/backend.sh','watch-plugin-removal']);
  }
});
console.log(`${count} native full Quit tests passed`);
