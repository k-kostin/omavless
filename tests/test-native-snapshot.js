// SPDX-License-Identifier: MIT
const assert = require('node:assert/strict');
const fs = require('node:fs');
const os = require('node:os');
const {spawnSync} = require('node:child_process');
const path = require('node:path');
const vm = require('node:vm');
const root = path.join(__dirname, '..');
const parser = vm.createContext({});
const parserSource = fs.readFileSync(path.join(root, 'plugin/NativeSnapshot.js'), 'utf8');
vm.runInContext(parserSource, parser);
let count = 0;
function test(name, action) { action(); count++; }
function fixture() {
  return {api:'omavless.control', version:1, id:'test', ok:true, revision:7, result:{
    schemaVersion:1, scope:'private_ui_metadata', instanceId:'instance-one', transition:null,
    desired:{connected:true, profileId:'profile-one', mode:'global', generation:8},
    lastKnownActual:'manualRecoveryRequired', healthFresh:false, liveHealth:'unavailable',
    profiles:[{id:'profile-one', name:'<b>Untranslated</b>', protocol:'vless', subscriptionId:'subscription-one', missing:false, favorite:true}],
    subscriptions:[{id:'subscription-one', name:'Provider display', updatedAt:1, profileCount:1, staleCount:0}],
    lastProfileId:'profile-one', startup:{configured:true, enabled:false, target:'last', profileId:'', mode:'rule'},
    onboardingComplete:true, routing:{storedPreset:'custom', customRuleCount:0}
  }};
}
function parse(value, previous) { return parser.parse(JSON.stringify(value), previous); }
test('DNS preference is closed optional metadata and never inferred for older owners', () => {
  assert.equal(parse(fixture()).dns, null);
  for (const preset of ['preset-default','google','cloudflare']) {
    const p=fixture();p.result.dns={preset,source:'bundled'};
    assert.equal(parse(p).dns.preset,preset);
  }
  for (const dns of [null,{preset:'quad9',source:'bundled'},{preset:'google',source:'unknown'},
    {preset:'google',source:'bundled',url:'https://private.invalid/key'}]) {
    const p=fixture();p.result.dns=dns;assert.equal(parse(p),null);
  }
});
test('native state is metadata, never live connected or disconnected inference', () => {
  const r = parse(fixture());
  assert.equal(r.healthFresh, false);
  assert.equal(r.liveHealth, 'unavailable');
  assert.equal(r.desired.connected, true);
  assert.equal(r.lastKnownActual, 'manualRecoveryRequired');
  assert.equal(r.profiles[0].name, '<b>Untranslated</b>');
  assert.equal(r.profiles[0].active, undefined);
});
test('subscription compatibility admits only a closed per-row reason', () => {
  for (const [protocol, compatibilityIssue] of [
    ['vless', 'unsupported_field'], ['trojan', 'unsupported_transport'],
    ['hysteria2', 'unsupported_option'], ['unsupported', 'unsupported_protocol']
  ]) {
    const p = fixture();
    p.result.profiles.push({id:'another', name:'Saved server', protocol,
      subscriptionId:'subscription-one', missing:false, favorite:false, compatibilityIssue});
    p.result.subscriptions[0].profileCount++;
    const snapshot = parse(p);
    assert(snapshot, 'subscription compatibility admits only a closed per-row reason');
    assert.equal(snapshot.profiles[0].compatibilityIssue, undefined);
    assert.equal(snapshot.profiles[1].compatibilityIssue, compatibilityIssue);
    const row = p.result.profiles[1];
    for (const patch of [
      {uri:'vless://synthetic-private'},
      {compatibilityIssue:'arbitrary-synthetic-value'},
      {compatibilityIssue:null},
      {protocol:'wireguard'},
      {subscriptionId:''}
    ]) {
      p.result.profiles[1] = {...row, ...patch};
      assert.equal(parse(p), null);
    }
  }
});
test('invalid fields fail without echoing input or modifying previous snapshot', () => {
  const previous = parse(fixture()), before = JSON.stringify(previous);
  const mutations = [
    p => p.version = 2, p => p.result.schemaVersion = 2, p => p.ok = false,
    p => p.result.healthFresh = true, p => p.result.liveHealth = 'healthy',
    p => p.result.lastKnownActual = 'arbitrary-private-error',
    p => p.result.transition = 'cutoverPreparing', p => p.result.password = 'secret',
    p => p.result.profiles[0].uri = 'vless://private-secret',
    p => p.result.subscriptions[0].url = 'https://private.invalid/key',
    p => p.result.profiles.push(p.result.profiles[0]),
    p => p.result.profiles[0].subscriptionId = 'unknown',
    p => p.result.profiles[0].name = '\uD800', p => p.result.lastProfileId = 'unknown',
    p => p.result.desired.connected = false, p => p.revision = 9007199254740992,
    p => p.result.startup.enabled = 'false', p => p.result.routing.customRuleCount = 129,
    p => p.result.profiles[0].name = 'x'.repeat(81), p => p.result.instanceId = '',
    p => p.result.subscriptions[0].staleCount = 2, p => p.revision = -1
  ];
  for (const mutate of mutations) { const p=fixture(); mutate(p); assert.equal(parse(p, previous), null); }
  for (const raw of ['', '{private secret', 'null', '[]', ' '.repeat(262145)]) assert.equal(parser.parse(raw, previous), null);
  assert.equal(JSON.stringify(previous), before);
});
test('same-instance stale revisions rejected; daemon restart accepted', () => {
  const old = parse(fixture()), p=fixture(); p.revision = 6;
  assert.equal(parse(p, old), null);
  p.result.instanceId = 'instance-two';
  assert.equal(parse(p, old).revision, 6);
});
test('maximum records and Unicode scalar names remain bounded', () => {
  const p=fixture(); p.result.profiles=[]; p.result.subscriptions=[]; p.result.lastProfileId='';
  for(let i=0;i<64;i++) p.result.subscriptions.push({id:'s'+i,name:'😀'.repeat(80),updatedAt:0,profileCount:4,staleCount:0});
  for(let i=0;i<256;i++) p.result.profiles.push({id:'p'+i,name:'😀'.repeat(80),protocol:'vless',subscriptionId:'s'+(i%64),missing:false,favorite:false});
  assert.equal(parse(p).profiles.length,256);
  p.result.profiles.push(p.result.profiles[0]); assert.equal(parse(p),null);
});
const service = fs.readFileSync(path.join(root,'plugin/Service.qml'),'utf8');
function statusHarness() {
  const calls={refresh:0,inventory:0,catalog:0};
  const context=vm.createContext({
    nativeOwner:false,nativeSnapshot:null,nativeSnapshotFailed:false,nativeRuntimeUnavailable:false,
    lastError:'',
    Qt:{callLater(){calls.refresh++}},refreshNativeObservation(){},
    runtimeInventoryRequested(){calls.inventory++},invalidateNativeSubscriptionResult(){},
    invalidateNativeDiagnosticsIdentity(){},nativeRoutingToolsVisible:false,_nativeUsageContext:null,
    _nativeProbeCacheFence:null,nativeTestFence:null,_nativeDetailsContext:null,_nativePingFence:null,
    _nativeTrafficFence:null,_nativeRulesFence:null,_nativeRouteFence:null,_nativeQrContext:null
  });
  vm.runInContext(parserSource,context);
  context.NativeSnapshot=context;
  const presentation=vm.createContext({});
  vm.runInContext(fs.readFileSync(path.join(root,'plugin/NativePresentation.js'),'utf8'),presentation);
  context.NativePresentation=presentation;
  let catalog=presentation.catalog(null), snapshot=null;
  Object.defineProperties(context,{
    nativeCatalog:{get:()=>catalog,set:value=>{catalog=value;calls.catalog++}},
    nativeSnapshot:{get:()=>snapshot,set:value=>{snapshot=value;context.snapshotChanged()}}
  });
  const start=service.indexOf('  function applyStatus(raw) {');
  const end=service.indexOf('\n  }',start)+4;
  vm.runInContext(service.slice(start,end),context);
  const admission=service.indexOf('  function enterNativeReadOnly() {');
  assert(admission>=0);
  vm.runInContext(service.slice(admission,service.indexOf('\n  }',admission)+4),context);
  const marker='  onNativeSnapshotChanged: {';
  const handler=service.indexOf(marker);
  vm.runInContext('function snapshotChanged(){'+service.slice(handler+marker.length,service.indexOf('\n  }',handler))+'}',context);
  vm.runInContext(`
    var parseCalls=0, jsonParse=JSON.parse
    JSON.parse=function(raw) { parseCalls++; return jsonParse(raw) }
  `,context);
  return {context,calls};
}
test('actual Service parses each status once and retains native refusal and previous snapshot semantics', () => {
  const {context:c,calls}=statusHarness();
  const valid=fixture();valid.result.profiles[0].name='Я😀';
  const raw=JSON.stringify(valid);
  const exact=raw+' '.repeat(262144-Buffer.byteLength(raw));
  assert.equal(c.applyStatus(exact),true);
  assert.equal(c.parseCalls,1);
  assert.equal(c.nativeOwner,true);
  assert.equal(c.nativeSnapshotFailed,false);
  const before=c.nativeSnapshot, catalog=c.nativeCatalog;
  const stale=fixture();stale.revision=6;
  const invalid=fixture();invalid.result.profiles[0].unexpected=true;
  const over=exact+' ';
  assert(over.length<262144 && Buffer.byteLength(over)>262144);
  for(const [reply,expectedParses] of [[over,0],[JSON.stringify(stale),1],[JSON.stringify(invalid),1],[' '.repeat(262145)+raw,0]]) {
    const parses=c.parseCalls;
    assert.equal(c.applyStatus(reply),false);
    assert.equal(c.parseCalls,parses+expectedParses);
    assert.equal(c.nativeOwner,true);
    assert.equal(c.nativeSnapshotFailed,true);
    assert.equal(c.nativeSnapshot,before);
    assert.equal(c.nativeCatalog,catalog);
    assert.equal(c.lastError,'');
  }
  assert.equal(calls.refresh,1);
  assert.equal(c.applyStatus('{'),false);
  assert.equal(c.parseCalls,4);
  assert.equal(c.nativeSnapshotFailed,true);
  assert.equal(c.nativeSnapshot,before);
  stale.result.instanceId='other-instance';
  assert.equal(c.applyStatus(JSON.stringify(stale)),true);
  assert.equal(c.parseCalls,5);
  assert.equal(c.nativeSnapshot.revision,6);
  assert.equal(c.nativeSnapshotFailed,false);
  assert.equal(c.lastError,'');
  c.nativeRuntimeUnavailable=true;
  assert.equal(c.applyStatus(raw),false);
  assert.equal(c.parseCalls,5);
  assert.equal(calls.inventory,1);
});
test('actual Service publishes only changed catalogs and refuses a complete legacy reply', () => {
  const {context:c,calls}=statusHarness();
  const status=fixture();
  assert.equal(c.applyStatus(JSON.stringify(status)),true);
  const catalog=c.nativeCatalog;
  status.revision++;
  status.result.lastKnownActual='stopping';
  assert.equal(c.applyStatus(JSON.stringify(status)),true);
  assert.equal(c.nativeCatalog,catalog);
  assert.equal(calls.catalog,1);
  status.result.profiles[0].missing=true;
  assert.equal(c.applyStatus(JSON.stringify(status)),true);
  assert.notEqual(c.nativeCatalog,catalog);
  assert.equal(c.nativeCatalog.profiles[0].missing,true);
  assert.equal(calls.catalog,2);

  const legacy={version:1,profiles:[{id:'legacy',name:'Legacy',device:'',active:false,protocol:'vless'}],
    activeId:'',lastId:'legacy',uptimeSeconds:0,onboardingComplete:true,
    capabilities:{core:'synthetic',protocols:['vless']},
    routing:{mode:'rule',source:'legacy',preset:'',configured:false,ruleCount:0,providerCount:0,
      customRuleCount:0,rulesUpdatedAt:0,ruleUpdateAvailable:false},
    coreSetup:{installed:true,tunReady:true,path:''},filePicker:{available:false,provider:''},
    desktopHelpers:{configEditorAvailable:false,qrEncoderAvailable:false},
    startup:{enabled:false,configured:false,target:'last',profileId:'',mode:'rule'}};
  for(const feature of ['subscriptions','subscriptionSearch','routingModes','connectionTest','liveTraffic',
    'trafficHistory','exitIp','conflictDetection','qr','trojanExperimental','hysteria2Experimental','tuicExperimental'])
    legacy.capabilities[feature]=false;
  const currentSnapshot=c.nativeSnapshot, currentCatalog=c.nativeCatalog;
  assert.equal(c.applyStatus(JSON.stringify(legacy)),false);
  assert.equal(c.parseCalls,4);
  assert.equal(c.nativeOwner,true);
  assert.equal(c.nativeSnapshotFailed,true);
  assert.equal(c.nativeSnapshot,currentSnapshot);
  assert.equal(c.nativeCatalog,currentCatalog);
  assert.equal(calls.refresh,3);
  assert.equal(calls.catalog,2);

  const cold=statusHarness();
  assert.equal(cold.context.applyStatus(JSON.stringify(legacy)),false);
  assert.equal(cold.context.nativeSnapshot,null);
  assert.equal(cold.context.nativeOwner,false);
  assert.equal(cold.calls.refresh,0);
});
test('launcher fences legacy and absent owners, and admits only the fixed startup cleanup', () => {
  const backend=path.join(root,'backend.sh');
  const dir=fs.mkdtempSync(path.join(os.tmpdir(),'omavless-launcher-'));
  const stub=path.join(dir,'omavless');
  function launch(target,args) {
    return spawnSync('/bin/sh',[backend,...args],{
      env:{PATH:dir,TEST_TARGET:target},encoding:'utf8',timeout:2000
    });
  }
  try {
    assert.equal(launch('rust',['status']).status,71);
    fs.writeFileSync(stub, [
      '#!/bin/sh',
      'case "$*" in',
      '  "plugin target") printf "%s\\n" "$TEST_TARGET" ;;',
      '  "plugin snapshot") printf "%s" "synthetic snapshot" ;;',
      '  "desktop cleanup") printf "%s" "synthetic cleanup" ;;',
      '  *) printf "%s" "unexpected dispatch"; exit 99 ;;',
      'esac',''
    ].join('\n'),{mode:0o700});
    for(const target of ['legacy','unknown','']) for(const args of [['status'],['cleanup-runtime']]) {
      const result=launch(target,args);
      assert.equal(result.status,71);assert.equal(result.stdout,'');
    }
    for(const args of [['subscription-save'],['custom-rules'],['delete'],['mark-active'],['notify-drop']]) {
      const result=launch('rust',args);
      assert.equal(result.status,70);assert.equal(result.stdout,'');
    }
    const status=launch('rust',['status']);
    assert.equal(status.status,0);assert.equal(status.stdout,'synthetic snapshot');
    const cleanup=launch('rust',['cleanup-runtime']);
    assert.equal(cleanup.status,0);assert.equal(cleanup.stdout,'synthetic cleanup');
    assert.equal(launch('rust',['cleanup-runtime','extra']).status,71);
  } finally { fs.rmSync(dir,{recursive:true,force:true}); }
  assert(service.includes('exitCode === 70 || exitCode === 71'));
  assert(service.includes('Component.onCompleted: Quickshell.execDetached(["bash", backendPath, "cleanup-runtime"])'));
  assert(!fs.readFileSync(backend,'utf8').includes('archive/python-legacy'));
});
test('cold native view has unavailable state and no alternate mutation pages', () => {
  const source=fs.readFileSync(path.join(root,'plugin/Panel.qml'),'utf8');
  assert(!/id: (panelFlick|settingsFlick|subscriptionsFlick)\b/.test(source));
  assert(source.includes('visible: !root.bootstrapRequired && root.page === "diagnostics"'));
  const start=source.indexOf('  readonly property var nativeView: {');
  const end=source.indexOf('\n  }',start);
  const presentation=vm.createContext({});
  vm.runInContext(fs.readFileSync(path.join(root,'plugin/NativePresentation.js'),'utf8'),presentation);
  const c=vm.createContext({root:{runtimePanelState:''},vless:{nativeSnapshot:null,nativeObservation:null,nativeSnapshotFailed:false},
    NativePresentation:presentation,nativeLifecyclePending:null});
  const project='(function(){'+source.slice(start+'  readonly property var nativeView: {'.length,end)+'})()';
  assert.equal(vm.runInContext(project,c).state,'unavailable');
  c.root.runtimePanelState='appStopped';
  assert.equal(vm.runInContext(project,c).state,'appStopped');
  const view=source.slice(source.indexOf('id: nativeFlick'),source.indexOf('      AdvancedDiagnostics {'));
  assert(view.includes('textFormat: Text.PlainText'));
  assert(view.includes('PlainText {'));
  assert(!/(?:^|\s)Text \{/.test(view));
  assert(!view.includes('Text.AutoText'));
  assert(view.includes('focusable: true; bordered: true'));
  assert(source.includes('return JSON.stringify(root.nativeIpc.diagnostics)'));
  assert(source.includes('readonly property var nativeIpc: NativePresentation.ipc'));
});
console.log(`${count} native snapshot tests passed`);
