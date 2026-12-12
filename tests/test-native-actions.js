// SPDX-License-Identifier: MIT
const {bindNativeTransport,transportExited}=require('./native-action-transport-fixture.js');
// Actual QML JS boundary; synthetic data only, no socket or private store.
const assert = require('node:assert/strict');
const fs = require('node:fs');
const path = require('node:path');
const vm = require('node:vm');
const parser = vm.createContext({});
vm.runInContext(fs.readFileSync(path.join(__dirname, '../plugin/NativeSnapshot.js'), 'utf8'), parser);
const presentation = vm.createContext({});
vm.runInContext(fs.readFileSync(path.join(__dirname, '../plugin/NativePresentation.js'), 'utf8'), presentation);
let count = 0;
function test(name, fn) { try { fn(); count++; } catch (e) { e.message = name + ': ' + e.message; throw e; } }
function frame(result) { return {api:'omavless.control', version:1, id:'synthetic-request', ok:true, revision:4, result}; }
function observation() {
  return frame({schemaVersion:1, scope:'local_runtime_observation', instanceId:'instance-one', transition:null,
    availability:'observed', desired:{connected:true, mode:'rule', generation:3}, lastKnownActual:'connected',
    manualRecoveryRequired:false, facts:{ownedCoreRunning:true, visibleMihomoCount:1, visibleTunCount:1,
      ownedControllerConfigVerified:true, desiredProfileMatchesOwned:true},
    verification:{serviceOwnership:false, tunOwnership:false, routes:false, dns:false, internet:false}});
}
function pending() { return {instanceId:'instance-one', operationId:'operation-one', action:'connect', revision:4}; }
function action() { return frame({schemaVersion:1, instanceId:'instance-one', operationId:'operation-one', action:'connect', applied:true}); }
function parseObservation(p) { return parser.parseObservation(JSON.stringify(p)); }
function parseAction(p, q=pending()) { return parser.parseAction(JSON.stringify(p), q); }
test('addressed Stop acknowledgement is bound and does not masquerade as an applied action', () => {
  const q = {instanceId:'instance-one',operationId:'stop-one',revision:4,targetOperationId:'operation-one'};
  const ack = frame({schemaVersion:1,instanceId:q.instanceId,operationId:q.operationId,
    action:'disconnect',targetOperationId:q.targetOperationId,accepted:true});
  assert.equal(parser.parseStopAdmission(JSON.stringify(ack),q).accepted,true);
  for(const key of ['targetOperationId','operationId','instanceId']) {
    const wrong={...ack,result:{...ack.result,[key]:'newer-operation'}};
    assert.equal(parser.parseStopAdmission(JSON.stringify(wrong),q),null);
  }
  assert.equal(parser.parseStopAdmission(JSON.stringify({...ack,revision:5}),q),null);
  assert.equal(parseAction(ack,{...q,action:'disconnect'}),null);
});
test('disconnect result keeps the verified stop outcome and rejects unrelated fields', () => {
  const q = {...pending(), action:'disconnect'};
  const p = action(); p.result.action = q.action;
  assert.equal(parseAction(p,q).stopGraceful, undefined);
  for (const graceful of [false, true]) {
    p.result.stopGraceful = graceful;
    assert.equal(parseAction(p,q).stopGraceful, graceful);
  }
  p.result.stopGraceful = 'false';
  assert.equal(parseAction(p,q), null);
  p.result.action = 'connect'; p.result.stopGraceful = false;
  assert.equal(parseAction(p), null);
  const recovery = {api:p.api, version:p.version, id:p.id, revision:p.revision + 1,
    ok:false, error:{code:'manual_recovery_required',message:'Manual recovery is required',
      retryable:false,details:{stopGraceful:false}}};
  assert.equal(parseAction(recovery,q).ok, false);
  assert.equal(parseAction(recovery,q).stopGraceful, false);
  const mode = {...q,action:'mode'};
  for (const graceful of [false, true]) {
    recovery.error.details.stopGraceful = graceful;
    assert.deepEqual(JSON.parse(JSON.stringify(parseAction(recovery,mode))),
      {ok:false,revision:recovery.revision,code:'manual_recovery_required',stopGraceful:graceful});
  }
  assert.equal(parseAction(recovery,{...q,action:'profile-delete'}), null);
  recovery.error.details.stopGraceful = 'false';
  assert.equal(parseAction(recovery,mode), null);
  recovery.error.details.stopGraceful = false;
  recovery.error.code = 'busy';
  assert.equal(parseAction(recovery,mode), null);
  recovery.error.code = 'manual_recovery_required';
  recovery.error.details.raw = 'rejected';
  assert.equal(parseAction(recovery,mode), null);
  assert.equal(parseAction(recovery,q), null);
});
test('subscription result keeps fixed import counts and refuses unrelated or malformed summaries',()=>{
  const q={...pending(),action:'subscription-refresh'};
  const p=action(); p.result.action=q.action;
  p.result.importSummary={accepted:2,duplicates:1,skipped:1,skipReasons:{duplicate:1,unsupported_transport:1}};
  assert.deepEqual(JSON.parse(JSON.stringify(parseAction(p,q).importSummary)),p.result.importSummary);
  assert.equal(parseAction(p),null);
  for(const summary of [{...p.result.importSummary,accepted:true},
    {...p.result.importSummary,skipReasons:{private:2}},
    {...p.result.importSummary,duplicates:2},
    {...p.result.importSummary,skipped:1024.5}])
    assert.equal(parseAction({...p,result:{...p.result,importSummary:summary}},q),null);
});
test('observed facts stay local and cached state remains separate', () => {
  const p=observation(); p.result.lastKnownActual='failed';
  const r=parseObservation(p);
  assert(r); assert.equal(r.lastKnownActual,'failed'); assert.equal(r.facts.ownedCoreRunning,true);
  assert.equal(r.revision,4); assert.equal(r.desired.generation,3);
  assert.equal(r.active,undefined); assert.equal(r.internet,undefined);
});
test('unavailable is null, not an empty/disconnected inventory', () => {
  const p=observation(); p.result.availability='unavailable'; p.result.facts=null;
  p.result.lastKnownActual='manualRecoveryRequired'; p.result.manualRecoveryRequired=true;
  const r=parseObservation(p); assert(r); assert.equal(r.facts,null);
  assert.equal(r.manualRecoveryRequired,true); assert.equal(r.desired.connected,true);
  p.result.facts={}; assert.equal(parseObservation(p),null);
});
test('exact observation schema, types, bounds and contradictory facts refuse', () => {
  const cases=[
    p=>p.version=2, p=>p.result.schemaVersion=2, p=>p.result.privateSecret='value',
    p=>p.result.verification.internet=true, p=>p.result.verification.extra=false,
    p=>p.result.facts.visibleMihomoCount=65, p=>p.result.facts.visibleTunCount=9,
    p=>p.result.facts.visibleTunCount=-1, p=>p.result.facts.visibleMihomoCount=0.5,
    p=>p.result.facts.ownedCoreRunning=false, p=>p.result.facts.desiredProfileMatchesOwned=false,
    p=>{p.result.facts.ownedControllerConfigVerified=false;p.result.facts.ownedCoreRunning=false;},
    p=>{p.result.facts.ownedControllerConfigVerified=false;p.result.desired.connected=false;},
    p=>p.result.manualRecoveryRequired=true, p=>p.result.lastKnownActual='unknown-state',
    p=>p.result.transition='cutoverPreparing', p=>p.result.desired.profileId='unrequested-private-id',
    p=>p.result.desired.mode='invalid', p=>p.result.desired.generation=9007199254740992,
    p=>p.result.availability='unknown', p=>p.result.facts=null, p=>p.result.instanceId='',
    p=>p.result.facts.ownedCoreRunning='true', p=>p.revision=-1, p=>delete p.result.verification
  ];
  for(const mutate of cases){const p=observation();mutate(p);assert.equal(parseObservation(p),null);}
});
test('visible inventories never imply named-core or TUN ownership', () => {
  const p=observation();p.result.facts.visibleMihomoCount=0;p.result.facts.visibleTunCount=0;
  assert(parseObservation(p)); // Owned child may be renamed; config may omit TUN.
  p.result.facts.ownedCoreRunning=false;p.result.facts.ownedControllerConfigVerified=false;
  p.result.facts.desiredProfileMatchesOwned=false;p.result.facts.visibleMihomoCount=3;p.result.facts.visibleTunCount=2;
  assert(parseObservation(p)); // Unrelated visible processes/interfaces are not ours.
});
test('optional attributed auxiliary count is bounded and never hides visible processes', () => {
  const p=observation();
  p.result.facts.visibleMihomoCount=2; p.result.facts.ownedAuxiliaryMihomoCount=1;
  const r=parseObservation(p); assert(r); assert.equal(r.facts.visibleMihomoCount,2);
  assert.equal(r.facts.ownedAuxiliaryMihomoCount,1);
  for(const invalid of [-1,2,0.5,'1',null]) {
    p.result.facts.ownedAuxiliaryMihomoCount=invalid; assert.equal(parseObservation(p),null);
  }
  p.result.facts.ownedAuxiliaryMihomoCount=1; p.result.facts.visibleMihomoCount=0;
  assert.equal(parseObservation(p),null);
});
test('managed TUN scope is optional bounded data, never a replacement for visible inventory', () => {
  const p=observation(); Object.assign(p.result.facts,{ownedAuxiliaryMihomoCount:0,visibleTunCount:2,managedTunCount:1});
  assert.equal(parseObservation(p).facts.managedTunCount,1);
  assert.equal(parseObservation(p).facts.visibleTunCount,2);
  for(const invalid of [-1,3,0.5,'1',null]) {
    p.result.facts.managedTunCount=invalid; assert.equal(parseObservation(p),null);
  }
});
test('metadata/observation join requires exact instance revision intent and generation', () => {
  const r=parseObservation(observation());
  const snapshot={instanceId:r.instanceId,revision:r.revision,lastKnownActual:r.lastKnownActual,desired:{...r.desired,profileId:'synthetic-profile'}};
  assert.equal(parser.coherent(snapshot,r),true);
  for(const mutate of [s=>s.instanceId='new-instance',s=>s.revision--,s=>s.revision++,
    s=>s.desired.generation++,s=>s.desired.mode='global',s=>s.desired.connected=false,
    s=>s.lastKnownActual='manualRecoveryRequired']) {
    const copy=JSON.parse(JSON.stringify(snapshot));mutate(copy);assert.equal(parser.coherent(copy,r),false);
  }
  assert.equal(parser.coherent(null,r),false);assert.equal(parser.coherent(snapshot,null),false);
});
test('action success requires exact pending identity and nonstale revision', () => {
  assert.equal(parseAction(action()).ok,true);
  const after=action();after.revision=5;assert.equal(parseAction(after).revision,5);
  for(const mutate of [p=>p.result.instanceId='new-instance',p=>p.result.operationId='other-operation',
    p=>p.result.action='disconnect',p=>p.result.applied=false,p=>p.result.schemaVersion=2,
    p=>p.result.secret='private',p=>p.revision=3,p=>p.ok=false,p=>delete p.result.operationId]) {
    const p=action();mutate(p);assert.equal(parseAction(p),null);
  }
  assert.equal(parseAction(action(),null),null);
  const q=pending();delete q.revision;assert.equal(parseAction(action(),q),null);
});
test('all canonical public error codes retain code and discard raw private message', () => {
  const source=fs.readFileSync(path.join(__dirname,'../crates/omavless-control-protocol/src/lib.rs'),'utf8');
  const start=source.indexOf('pub const fn as_str(');
  const body=source.slice(start,source.indexOf('\n    }',start));
  const codes=[...body.matchAll(/=> "([a-z_]+)"/g)].map(m=>m[1]);
  assert.equal(codes.length,17);
  for(const code of codes){
    const p={api:'omavless.control',version:1,id:'request',ok:false,revision:code === 'cancelled' ? 5 : 4,
      error:{code,message:'https://private.invalid/password?key=private-token',retryable:false}};
    const r=parseAction(p);assert(r,code);assert.equal(r.ok,false);assert.equal(r.code,code);
    assert(!JSON.stringify(r).includes('private'));assert.equal(r.message,undefined);
  }
  const p={api:'omavless.control',version:1,id:'request',ok:false,revision:4,error:{code:'private_fake_code',message:'secret',retryable:false}};
  assert.equal(parseAction(p),null);
});
test('malformed oversized and invalid Unicode inputs fail without throwing or echo', () => {
  const before=JSON.stringify(pending());
  for(const raw of ['', 'private-malformed', 'null', '[]', '{}', JSON.stringify(observation())+'{}',
    ' '.repeat(8193), '\uD800', JSON.stringify(action()).replace('connect','\uD800'),
    JSON.stringify(observation()).replace('instance-one','😀'.repeat(3000))]) {
    assert.equal(parser.parseObservation(raw),null);
    assert.equal(parser.parseAction(raw,pending()),null);
  }
  assert.equal(JSON.stringify(pending()),before);
});
function serviceHarness() {
  const source=fs.readFileSync(path.join(__dirname,'../plugin/Service.qml'),'utf8');
  const context=vm.createContext({NativeSnapshot:parser,NativePresentation:presentation,nativeOwner:true,nativeRuntimeUnavailable:false,nativeSnapshotFailed:false,
    nativeSnapshot:{instanceId:'instance-one',revision:4,lastKnownActual:'disconnected',desired:{connected:false,mode:'rule',generation:3},
      profiles:[{id:'profile-one',missing:false,subscriptionId:'',favorite:false},{id:'profile-missing',missing:true,subscriptionId:''},
        {id:'profile-managed',missing:false,subscriptionId:'subscription-one',favorite:false}],subscriptions:[],lastProfileId:''},
    nativeObservation:{instanceId:'instance-one',revision:4,desired:{connected:false,mode:'rule',generation:3},
      availability:'observed',lastKnownActual:'disconnected',manualRecoveryRequired:false},nativePending:null,nativeOutcomeUnknown:false,
    nativeActionCode:'',nativeSubscriptionDraft:null,nativeSubscriptionCode:'',nativeQuitting:false,_nativeOperationSerial:0,backendPath:'/synthetic/backend.sh',
    nativeConnectionTransitionTimeout:{stop(){}},
    nativeRefusalVerificationTimeout:{stop(){},restart(){}},nativeRefusalVerification:null,
    nativeActionProcess:{command:[],running:false},nativeStopProcess:{command:[],running:false},nativeStopAttempt:null,
    profiles:[{id:'legacy-profile',active:false}]});
  bindNativeTransport(context,source);
  for(const name of ['nativeActionRunning','nativeFactsCurrent','nativeCanAct','nativeCanStop','nativeCanTargetedStop']) {
    const match=source.match(new RegExp('readonly property bool '+name+': ([\\s\\S]*?)(?=\\n  (?:readonly )?property|\\n  function)'));
    assert(match,name);
    vm.runInContext('Object.defineProperty(this,"'+name+'",{get:function(){return ('+match[1].trim()+');}});',context);
  }
  for(const name of ['requestNativeAction','requestNativeTargetedStop','finishNativeTargetedStop',
    'beginNativeProfileLifecycleTransition','submitCatalogAction','isValidName','reconcileNativeAction','acceptRefreshedNativeState']) {
    const start=source.indexOf('  function '+name+'(');
    const end=source.indexOf('\n  }',start)+4;
    assert(start>=0 && end>start,name);
    vm.runInContext(source.slice(start,end),context);
  }
  for(const [file,name] of [['NativeProfiles','requestNativeProfileAction'],['NativeSubscriptions','clearCodeWithoutDraft']]) {
    const module=fs.readFileSync(path.join(__dirname,'../plugin/'+file+'.qml'),'utf8');
    const start=module.indexOf('  function '+name+'('),end=module.indexOf('\n  }',start)+4;
    assert(start>=0,name);
    vm.runInContext(module.slice(start,end),context);
  }
  context.submit=context.submitCatalogAction;
  context.subscriptionActions=context;
  return context;
}
test('actual Service actions are pending, do not optimistically change state, and reject doubleclick', () => {
  for(const action of ['connect','disconnect','mode']) {
    const c=serviceHarness(), before=JSON.stringify([c.nativeSnapshot,c.nativeObservation,c.profiles]);
    assert.equal(c.requestNativeAction(action,'profile-one','global'),true);
    assert.equal(c.nativeActionProcess.running,true);
    assert.equal(c.nativePending.action,action);
    assert.equal(c.actionTransport.request.instanceId,'instance-one');
    assert.equal(c.actionTransport.request.revision,4);
    assert.equal(c.nativeActionProcess.command[2],'native-'+action);
    assert.equal(c.nativeActionProcess.command[5],c.nativePending.operationId);
    assert.equal(c.requestNativeAction('disconnect','',''),action === 'connect');
    assert.equal(c.requestNativeAction('disconnect','',''),false);
    transportExited(c);
    assert.equal(c.requestNativeAction('disconnect','',''),false); // Pending persists after transport ends.
    assert.equal(JSON.stringify([c.nativeSnapshot,c.nativeObservation,c.profiles]),before);
  }
});
test('actual Service sends addressed Stop separately and keeps original command for reconciliation', () => {
  for(const state of ['accepted','unknown','refused']) {
    const c=serviceHarness();
    assert(c.requestNativeAction('connect','profile-one','rule'));
    const original=c.nativePending, receipt=c.actionTransport.request, originalCommand=JSON.stringify(c.nativeActionProcess.command);
    assert.equal(c.nativeCanStop,false);
    assert.equal(c.nativeCanTargetedStop,true);
    assert(c.requestNativeAction('disconnect','',''));
    const q=c.nativeStopAttempt;
    assert.deepEqual(Array.from(c.nativeStopProcess.command.slice(2)),[
      'native-disconnect',receipt.instanceId,String(receipt.revision),q.operationId,original.operationId]);
    assert.equal(c.nativePending,original);
    assert.equal(JSON.stringify(c.nativeActionProcess.command),originalCommand);
    assert.equal(c.requestNativeAction('disconnect','',''),false);
    c.nativeStopProcess.running=false;
    const ack=frame({schemaVersion:1,instanceId:q.instanceId,operationId:q.operationId,
      action:'disconnect',targetOperationId:q.targetOperationId,accepted:true});
    const refusal={api:ack.api,version:ack.version,id:ack.id,ok:false,revision:ack.revision,
      error:{code:'conflict',message:'conflict',retryable:false}};
    c.finishNativeTargetedStop(state === 'unknown' ? 73 : state === 'refused' ? 1 : 0,
      JSON.stringify(state === 'refused' ? refusal : ack));
    assert.equal(c.nativeStopAttempt.state,state);
    assert.equal(c.nativePending,original);
    assert.equal(c.nativeCanTargetedStop,state === 'refused');
    transportExited(c);
    c.nativeOutcomeUnknown=true;
    assert.equal(c.nativeCanTargetedStop,false);
    assert.equal(c.reconcileNativeAction(),state === 'accepted');
    assert.equal(JSON.stringify(c.nativeActionProcess.command),originalCommand);
  }
});
test('panel keyboard toggle and explicit button share the original Connect target', () => {
  const c=serviceHarness();
  const panel=fs.readFileSync(path.join(__dirname,'../plugin/Panel.qml'),'utf8');
  for(const name of ['nativePowerAction','nativeToggleConnection']) {
    const start=panel.indexOf('  function '+name+'(');
    const end=panel.indexOf('\n  }',start)+4;
    assert(start>=0 && end>start,name);
    vm.runInContext(panel.slice(start,end),c);
  }
  c.modalInputActive=false;c.nativeView={connected:false,activeId:'old-active'};
  c.nativeTransitionKind='server';c.nativePowerProfileId='old-target';
  c.vless={requestNativeAction:c.requestNativeAction};
  Object.defineProperty(c.vless,'nativeCanTargetedStop',{get:()=>c.nativeCanTargetedStop});
  assert(c.requestNativeAction('connect','profile-one','rule'));
  c.modalInputActive=true;assert.equal(c.nativeToggleConnection(),false);
  c.modalInputActive=false;assert.equal(c.nativeToggleConnection(),true);
  assert.equal(c.nativePowerProfileId,'old-target');
  assert.equal(c.nativeStopAttempt.targetOperationId,c.nativePending.operationId);
  assert.match(panel,/t === "t" \|\| t === "T"\) root.nativeToggleConnection\(\)/);
  assert.match(panel,/function down\(\): string \{[\s\S]*?vless.requestNativeAction\("disconnect", "", ""\)/);
});
test('preparation failure releases the reserved action without starting its process', () => {
  const c=serviceHarness();
  c.subscriptionActions={clearCodeWithoutDraft(){throw Error('synthetic preparation failure')}};
  assert.equal(c.requestNativeAction('connect','profile-one','rule'),false);
  assert.equal(c.nativePending,null);assert.equal(c.actionTransport.request,null);
  assert.equal(c.nativeActionProcess.running,false);assert.equal(c.nativeActionCode,'internal_error');
  c.subscriptionActions=c;
  assert(c.requestNativeAction('connect','profile-one','rule'));
});
test('actual Service refuses unsupported, missing or stale action admission', () => {
  for(const [action,profile,mode] of [['raw','profile-one','rule'],['connect','unknown','rule'],
    ['connect','profile-missing','rule'],['mode','','invalid']]) {
    const c=serviceHarness();assert.equal(c.requestNativeAction(action,profile,mode),false);
    assert.equal(c.nativePending,null);assert.equal(c.nativeActionProcess.running,false);
  }
  for(const mutate of [c=>c.nativeOwner=false,c=>c.nativeSnapshotFailed=true,
    c=>c.nativeObservation.revision++,c=>c.nativeObservation.instanceId='new-instance',
    c=>c.nativeObservation.desired.generation++,c=>c.nativeObservation.availability='unavailable',
    c=>c.nativeObservation.manualRecoveryRequired=true]) {
    const c=serviceHarness();mutate(c);assert.equal(c.requestNativeAction('connect','profile-one','rule'),false);
    assert.equal(c.nativePending,null);
  }
});
test('a retained cancellable subscription job does not occupy urgent Disconnect', () => {
  const c=serviceHarness();
  c.nativeBatchBusy=true;c.nativeBatchJob={kind:'subscriptions',subscriptionId:'subscription-one',state:'running',cancellable:true};
  assert.equal(c.nativeCanStop,true);assert.equal(c.requestNativeAction('disconnect','',''),true);
  assert.equal(c.nativeActionProcess.command[2],'native-disconnect');
});
test('actual Service unknown-outcome retry preserves the entire original command identity', () => {
  const c=serviceHarness();assert.equal(c.requestNativeAction('connect','profile-one','global'),true);
  const pendingBefore=JSON.stringify(c.actionTransport.request), commandBefore=JSON.stringify(c.nativeActionProcess.command);
  assert.equal(c.reconcileNativeAction(),false); // Cannot overlap running request.
  transportExited(c);c.nativeOutcomeUnknown=true;
  c.nativeSnapshot.instanceId='new-instance';c.nativeSnapshot.revision=0;
  assert.equal(c.reconcileNativeAction(),true);
  assert.equal(JSON.stringify(c.actionTransport.request),pendingBefore);
  assert.equal(JSON.stringify(c.nativeActionProcess.command),commandBefore);
  assert.equal(c._nativeOperationSerial,1);
});
test('failed profile snapshot preserves explicit Disconnect using independent runtime observation', () => {
  for(const cached of [true,false]) {
    const c=serviceHarness();c.nativeSnapshotFailed=true;
    c.nativeObservation.revision=7;
    if(!cached)c.nativeSnapshot=null;
    assert.equal(c.nativeCanAct,false);
    assert.equal(c.requestNativeAction('disconnect','',''),true);
    assert.equal(c.actionTransport.request.instanceId,'instance-one');
    assert.equal(c.actionTransport.request.revision,7);
    assert.equal(c.nativeActionProcess.command[4],'7');
  }
  const c=serviceHarness();c.nativeSnapshotFailed=true;c.nativeObservation=null;
  assert.equal(c.requestNativeAction('disconnect','',''),false);
});
test('recovery and missing controller observations retain only the explicit stop request', () => {
  for(const observation of [null, {availability:'unavailable'}, {manualRecoveryRequired:true}]) {
    const c=serviceHarness();
    c.nativeSnapshot.lastKnownActual='manualRecoveryRequired';c.nativeObservation=observation;
    assert.equal(c.requestNativeAction('connect','profile-one','rule'),false);
    assert.equal(c.requestNativeAction('mode','','global'),false);
    assert.equal(c.requestNativeAction('disconnect','',''),true);
    assert.equal(c.nativeSnapshot.lastKnownActual,'manualRecoveryRequired');
    assert.equal(c.requestNativeAction('disconnect','',''),false);
  }
});
test('stop still requires runtime authority and settled mutation outcome', () => {
  for(const mutate of [c=>c.nativeOwner=false,
    c=>{c.nativeSnapshotFailed=true;c.nativeObservation=null},
    c=>{c.nativeSnapshot=null;c.nativeObservation.availability='unavailable'},
    c=>c.nativePending={},c=>c.nativeQuitting=true,c=>c.nativeActionProcess.running=true,c=>c.nativeOutcomeUnknown=true]) {
    const c=serviceHarness();mutate(c);
    assert.equal(c.requestNativeAction('disconnect','',''),false);
    assert.equal(c.nativeActionProcess.command.length,0);
  }
});
test('same revision and instance never hide a cached manual-recovery mismatch', () => {
  const c=serviceHarness();
  c.nativeSnapshot.lastKnownActual='manualRecoveryRequired';
  assert.equal(c.nativeFactsCurrent,false);
  assert.equal(c.requestNativeAction('connect','profile-one','rule'),false);
  c.nativeObservation.lastKnownActual='manualRecoveryRequired';
  // Even contradictory cached boolean input cannot override snapshot refusal.
  assert.equal(c.nativeFactsCurrent,true);
  assert.equal(c.nativeCanAct,false);
  assert.equal(c.requestNativeAction('mode','','global'),false);
  assert.equal(c.requestNativeAction('disconnect','',''),true);
  assert.equal(c.nativePending.action,'disconnect');
});
test('actual Service acknowledgement requires reviewed coherent facts and no running action', () => {
  const c=serviceHarness();c.requestNativeAction('connect','profile-one','global');
  c.nativeOutcomeUnknown=true;
  assert.equal(c.acceptRefreshedNativeState(),false);
  transportExited(c);c.nativeSnapshotFailed=true;
  assert.equal(c.acceptRefreshedNativeState(),false);
  c.nativeSnapshotFailed=false;c.nativeObservation.revision++;
  assert.equal(c.acceptRefreshedNativeState(),false);
  c.nativeObservation.revision--;c.nativeOutcomeUnknown=false;
  assert.equal(c.acceptRefreshedNativeState(),false);
  assert(c.nativePending);
  c.nativeOutcomeUnknown=true;c.nativeActionCode='conflict';
  const before=JSON.stringify([c.nativeSnapshot,c.nativeObservation]);
  assert.equal(c.acceptRefreshedNativeState(),true);
  assert.equal(c.nativePending,null);assert.equal(c.nativeOutcomeUnknown,false);assert.equal(c.nativeActionCode,'');
  assert.equal(JSON.stringify([c.nativeSnapshot,c.nativeObservation]),before);
});
test('profile mutations keep private input out of argv and preserve exact retry', () => {
  for(const [action,value,input] of [['profile-rename','Private <b>name</b>','profile-one\nPrivate <b>name</b>'],
    ['profile-favorite',true,'profile-one\non'],['profile-delete',null,'profile-one']]) {
    const c=serviceHarness(), before=JSON.stringify(c.nativeSnapshot);
    assert.equal(c.requestNativeProfileAction(action,'profile-one',value),true);
    assert.equal(c.actionTransport.request.input,input);
    assert.equal(c.nativeActionProcess.command.length,6);
    assert(!JSON.stringify(c.nativeActionProcess.command).includes('profile-one'));
    assert(!JSON.stringify(c.nativeActionProcess.command).includes('Private'));
    assert.equal(c.nativeActionProcess.stdinEnabled,true);
    assert.equal(c.requestNativeProfileAction(action,'profile-one',value),false);
    const saved=JSON.stringify(c.actionTransport.request);
    transportExited(c);c.nativeActionProcess.stdinEnabled=false;c.nativeOutcomeUnknown=true;
    assert.equal(c.reconcileNativeAction(),true);
    assert.equal(c.nativeActionProcess.stdinEnabled,true);
    assert.equal(JSON.stringify(c.actionTransport.request),saved);
    assert.equal(JSON.stringify(c.nativeSnapshot),before);
    const reply=action === 'profile-delete' ? frame({schemaVersion:1,instanceId:'instance-one',operationId:c.nativePending.operationId,action,applied:true}) : null;
    if(reply) assert.equal(parseAction(reply,c.actionTransport.request).ok,true);
  }
});
test('profile validation refuses managed rename/delete and malformed or stale intent', () => {
  for(const [action,id,value] of [['profile-rename','profile-managed','name'],['profile-delete','profile-managed',null],
    ['profile-delete','unknown',null],['profile-rename','profile-one',''],['profile-rename','profile-one','x'.repeat(81)],
    ['profile-rename','profile-one','two\nlines'],['profile-favorite','profile-one','true'],['raw','profile-one',null]]) {
    const c=serviceHarness();assert.equal(c.requestNativeProfileAction(action,id,value),false);assert.equal(c.nativePending,null);
  }
  const managed=serviceHarness();assert.equal(managed.requestNativeProfileAction('profile-favorite','profile-managed',true),true);
  const stale=serviceHarness();stale.nativeObservation.revision++;
  assert.equal(stale.requestNativeProfileAction('profile-delete','profile-one',null),false);
});
test('new accepted connection action clears only completed subscription feedback',()=>{
  for(const action of ['connect','disconnect','mode']) {
    const c=serviceHarness();c.nativeSubscriptionCode='fetchFailed';
    assert(c.requestNativeAction(action,'profile-one','rule'));assert.equal(c.nativeSubscriptionCode,'');
    const editing=serviceHarness();editing.nativeSubscriptionDraft={token:'editor'};editing.nativeSubscriptionCode='rejected';
    assert(editing.requestNativeAction(action,'profile-one','rule'));assert.equal(editing.nativeSubscriptionCode,'rejected');
  }
  const refused=serviceHarness();refused.nativeSubscriptionCode='fetchFailed';
  assert(!refused.requestNativeAction('connect','missing','rule'));assert.equal(refused.nativeSubscriptionCode,'fetchFailed');
});
test('optional core counters stay bounded and never promote internet verification',()=>{
  const p=observation();
  p.result.coreDiagnostics={scope:'latest_owned_core_log_counts',dnsErrors:3,tlsErrors:0,timeoutErrors:1,
    connectionErrors:0,otherWarnings:0,oversizedLines:0,readFailed:false,finished:false,incomplete:false};
  const parsed=parser.parseObservation(JSON.stringify(p));assert(parsed);assert.equal(parsed.coreDiagnostics.dnsErrors,3);
  for(const mutate of [d=>d.dnsErrors=-1,d=>d.tlsErrors=4294967296,d=>d.timeoutErrors=true,
    d=>d.connectionErrors=0.5,d=>d.scope='other',d=>d.raw='private-token',d=>d.finished='true']) {
    const bad=JSON.parse(JSON.stringify(p));mutate(bad.result.coreDiagnostics);
    assert.equal(parser.parseObservation(JSON.stringify(bad)),null);
  }
  p.result.coreDiagnostics=null;assert(parser.parseObservation(JSON.stringify(p)));
  delete p.result.coreDiagnostics;assert(parser.parseObservation(JSON.stringify(p)));
});
test('T3 log-hint extension preserves coherent disconnected action admission',()=>{
  const p=observation();
  p.result.coreLogHints={schemaVersion:1,scope:'latest_owned_core_log_categories',availability:'unavailable',
    items:null,incomplete:null,interpretation:'log_hints_not_health'};
  assert(parseObservation(p));
  p.result.coreLogHints.availability='observed'; p.result.coreLogHints.incomplete=false;
  const categories=['dns','tls','timeout','connection','other','oversized','tun_setup','firewall_setup','setup_permission'];
  p.result.coreLogHints.items=Array.from({length:24},(_,i)=>({sequence:i+1,category:categories[i%categories.length]}));
  assert(parseObservation(p));
  assert.equal(parseObservation(p).coreLogHints,undefined); // not a raw-log UI surface
  const copy=()=>JSON.parse(JSON.stringify(p));
  for(const mutate of [
    r=>r.raw='private',r=>r.coreLogHints.raw='vless://private',
    r=>r.coreLogHints.schemaVersion=2,r=>r.coreLogHints.interpretation='healthy',
    r=>r.coreLogHints.items.push({sequence:25,category:'dns'}),
    r=>r.coreLogHints.items[0].category='password=private',
    r=>r.coreLogHints.items[0].sequence=0,r=>r.coreLogHints.items[0].sequence=true,
    r=>r.coreLogHints.items[1].sequence=1,r=>r.coreLogHints.items[0].sequence=4294967296,
    r=>r.coreLogHints.items[0].raw='https://private.invalid',
    r=>r.coreLogHints.availability='unknown',r=>r.coreLogHints.incomplete=null
  ]){const bad=copy();mutate(bad.result);assert.equal(parseObservation(bad),null);}
  p.result.coreLogHints=null; assert(parseObservation(p));
  delete p.result.coreLogHints; assert(parseObservation(p));
});
console.log(`${count} native action/observation tests passed`);
