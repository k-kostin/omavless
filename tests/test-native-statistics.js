// SPDX-License-Identifier: MIT
const assert=require('node:assert/strict'),fs=require('node:fs'),vm=require('node:vm');
const service=fs.readFileSync(__dirname+'/../plugin/Service.qml','utf8');
const panel=fs.readFileSync(__dirname+'/../plugin/Panel.qml','utf8');
const parser=vm.createContext({});vm.runInContext(fs.readFileSync(__dirname+'/../plugin/NativeSnapshot.js','utf8'),parser);
const presentation=vm.createContext({});vm.runInContext(fs.readFileSync(__dirname+'/../plugin/NativePresentation.js','utf8'),presentation);
const fence={instanceId:'runtime',revision:7};
const result={schemaVersion:1,scope:'private_recorded_tun_bytes',availability:'recorded',instanceId:'runtime',enabled:true,
 periodStartedAtUtc:100,receivedBytes:'18446744073709551615',sentBytes:'9007199254740993',partial:true,controlRevision:2};
const frame=(r=result)=>JSON.stringify({api:'omavless.control',version:1,id:'statistics',ok:true,revision:7,result:r});
const controller=fs.readFileSync(__dirname+'/../plugin/NativeStatistics.qml','utf8');
const section=fs.readFileSync(__dirname+'/../plugin/RecordedTrafficSettings.qml','utf8');
function property(source,name,indent=2) {
 const lines=source.split('\n'), prefix=' '.repeat(indent);
 const i=lines.findIndex(line=>line.startsWith(prefix+name+':')
   || line.startsWith(prefix+'readonly property ')&&line.includes(' '+name+':'));
 assert(i>=0,name);
 let expr=lines[i].slice(lines[i].indexOf(':')+1);
 for(let j=i+1;j<lines.length&&lines[j].startsWith(prefix+'  ');j++)expr+='\n'+lines[j];
 return expr;
}
function bind(c,source,name,indent) {
 const expression=new vm.Script('('+property(source,name,indent)+')');
 Object.defineProperty(c,name,{get:()=>expression.runInContext(c)});
}
function loadMethod(c,source,name) {
 const a=source.indexOf('  function '+name+'('), b=source.indexOf('\n  }',a)+4;
 assert(a>=0,name);
 vm.runInContext(source.slice(a,b),c);
}
function context(){
 const c=vm.createContext({NativeSnapshot:parser,NativePresentation:presentation,nativeSnapshotFailed:false,nativeOwner:true,
 nativeRuntimeUnavailable:false,nativePending:null,nativeQuitting:false,nativeStatisticsVisible:true,
 nativeActionRunning:false,nativeOutcomeUnknown:false,nativeBatchBusy:false,
 _fact:{available:true,instanceId:'runtime',ownerRevision:7,enabled:false,since:0,revision:0},
 _pending:null,_error:'',_read:null,_generation:0,_nativeOperationSerial:0,backendPath:'/fixture/backend.sh',
 nativeSnapshot:{instanceId:'runtime',revision:7,lastKnownActual:'disconnected',desired:{connected:false,generation:0,mode:'rule'}},
 nativeObservation:{manualRecoveryRequired:false,availability:'observed',instanceId:'runtime',revision:7,lastKnownActual:'disconnected',desired:{connected:false,generation:0,mode:'rule'},facts:{ownedCoreRunning:false,visibleMihomoCount:0,ownedAuxiliaryMihomoCount:0,visibleTunCount:0,managedTunCount:0}},
 statisticsProcess:{createObject:(_,p)=>({...p,running:false})}});
 c.root=c;c.statistics=c;
 for(const name of ['nativeFactsCurrent','nativeCanAct'])bind(c,service,name);
 const start=service.indexOf('  NativeStatistics {'), end=service.indexOf('\n  }',start);
 assert(start>=0);
 const wiring=service.slice(start,end);
 for(const name of ['active','factsCurrent','owner','mutationAllowed','nextOperationSerial'])bind(c,wiring,name,4);
 for(const name of ['error','reading','saving','eligible','canCheck','currentFact','canSave'])bind(c,controller,name);
 for(const name of ['currentValue','admissionFact','contextCurrent','read','requestChange','mutationMatches','finish'])loadMethod(c,controller,name);
 const from=controller.indexOf('  onEligibleChanged: '), to=controller.indexOf('\n  }',from)+4;
 vm.runInContext('function eligibilityChanged() '+controller.slice(from+'  onEligibleChanged: '.length,to),c);
 return c;
}
function target(c,change={}) {
 return {instanceId:c._fact.instanceId,revision:c._fact.revision,since:c._fact.since,...change};
}
let count=0;function test(name,f){try{f();count++}catch(e){e.message=name+': '+e.message;throw e;}}
test('exact decimal u64 survives without floating-point rounding and UTC is bounded',()=>{
 const value=parser.parseStatistics(frame(),fence);assert.equal(value.received,result.receivedBytes);assert.equal(value.sent,'9007199254740993');
 assert.equal(parser.statisticsBytes(value.received,'en'),'18,446,744,073,709,551,615');
 assert.equal(parser.statisticsBytes('1000','ru'),'1\u00a0000');
 for(const n of ['01','-1','1.0','18446744073709551616','1e6',9007199254740993])assert.equal(parser.statisticsBytes(n,'en'),'--');
 assert.equal(parser.statisticsSince(0),'');assert.equal(parser.statisticsSince(1),'1970-01-01 00:00 UTC');assert.equal(parser.statisticsSince(253402300799),'9999-12-31 23:59 UTC');assert.equal(parser.statisticsSince(253402300800),'');
});
test('malformed private extra fields and stale epoch do not become zeros',()=>{
 for(const mutate of [p=>p.revision++,p=>p.result.instanceId='other',p=>p.result.receivedBytes=1,p=>p.result.sentBytes='18446744073709551616',p=>p.result.path='private',p=>p.result.partial='true',p=>p.result.periodStartedAtUtc=0,p=>p.result.controlRevision=-1]){const p=JSON.parse(frame());mutate(p);assert.equal(parser.parseStatistics(JSON.stringify(p),fence),null);}
 const unavailable=parser.parseStatistics(frame({schemaVersion:1,scope:result.scope,availability:'unavailable',instanceId:'runtime'}),fence);assert.equal(unavailable.available,false);assert.equal(unavailable.received,undefined);
});
test('Off-only request keeps lifecycle pending independent and duplicate activation bounded',()=>{
 const c=context();assert(c.canSave);assert(c.requestChange('on',target(c)));const p=c._pending;
 assert.equal(p.command[2],'native-statistics-configure');assert.equal(p.command[7],'on');assert.equal(c.nativePending,null);
 assert(!c.requestChange('on',target(c)));assert.equal(c._fact.enabled,false,'no optimistic enabled state');
 c.nativeSnapshot.desired.connected=true;assert(!c.canSave);
});
test('late pre-action read cannot overwrite the acknowledged new state',()=>{
 const c=context();assert(c.read(false));const read=c._read;
 assert(c.requestChange('on',target(c)));const p=c._pending;
 assert(c.finish(p,0,frame({...result,operationId:p.context.operationId,receivedBytes:'0',sentBytes:'0',controlRevision:1})));
 assert.equal(c._fact.revision,1);assert(!c.finish(read,0,frame({...result,enabled:false,controlRevision:0})));
 assert.equal(c._fact.revision,1);
});
test('refusal with already-matching cached value cannot claim success or retry',()=>{
 const c=context();c._fact.enabled=true;assert(c.requestChange('off',target(c)));const p=c._pending;
 const rejected=JSON.stringify({api:'omavless.control',version:1,id:'s',ok:false,revision:7,error:{code:'conflict'}});
 assert(!c.finish(p,1,rejected));assert.equal(c._fact,null);assert.equal(c._error,'error.conflict');assert.equal(c._pending,null);assert.equal(c._nativeOperationSerial,1);
});
test('unknown is local, preserves Disconnect admission, and requires explicit current-value check',()=>{
 const c=context();assert(c.requestChange('on',target(c)));assert(!c.finish(c._pending,1,''));
 assert.equal(c._error,'stats.unconfirmed');assert.equal(c.nativeOutcomeUnknown,false);assert.equal(c.nativePending,null);assert(!c.canSave);
 assert(c.read(false));c.finish(c._read,0,frame());assert.equal(c._error,'stats.unconfirmed');
 assert(c.read(true));c.finish(c._read,0,frame());assert.equal(c._error,'');assert.equal(c._nativeOperationSerial,1);
});
test('wrong reset period or restarted runtime cannot apply an old completion',()=>{
 const c=context();
 assert(!c.requestChange('reset',target(c)),'no established period to review');
 c._fact.since=100;
 for(const wrong of [{instanceId:'other'},{revision:99},{since:101}])
  assert(!c.requestChange('reset',target(c,wrong)));
 assert(c.requestChange('reset',target(c)));const p=c._pending;
 assert.deepEqual(Array.from(p.command.slice(2)),['native-statistics-reset','runtime','7','0',p.context.operationId]);
 c.nativeSnapshot.instanceId=c.nativeObservation.instanceId='new-runtime';
 assert(c.nativeFactsCurrent);
 assert(!c.finish(p,0,frame({...result,operationId:p.context.operationId})));
 assert.equal(c._fact,null);
 assert.equal(c.error,'stats.unconfirmed');
});
test('mutation receipt proves the requested configure or reset postcondition',()=>{
 for(const change of [r=>r.enabled=false,r=>r.controlRevision=0,r=>r.controlRevision=2]) {
  const c=context();assert(c.requestChange('on',target(c)));const p=c._pending;
  const r={...result,operationId:p.context.operationId,receivedBytes:'0',sentBytes:'0',controlRevision:1};change(r);
  assert(!c.finish(p,0,frame(r)));assert.equal(c._error,'stats.unconfirmed');assert.equal(c._fact,null);
 }
 for(const change of [r=>r.receivedBytes='1',r=>r.sentBytes='1',r=>r.partial=true,r=>r.enabled=true,r=>r.controlRevision=2,r=>r.periodStartedAtUtc=0]) {
  const c=context();c._fact.since=100;assert(c.requestChange('reset',target(c)));const p=c._pending;
  const r={...result,operationId:p.context.operationId,enabled:false,receivedBytes:'0',sentBytes:'0',partial:false,controlRevision:1};change(r);
  assert(!c.finish(p,0,frame(r)));assert.equal(c._error,'stats.unconfirmed');assert.equal(c._fact,null);
 }
 const c=context();c._fact.since=100;assert(c.requestChange('reset',target(c)));const p=c._pending;
 // A reset within the same UTC second is still a new revision, not a new clock claim.
 assert(c.finish(p,0,frame({...result,operationId:p.context.operationId,enabled:false,receivedBytes:'0',sentBytes:'0',partial:false,controlRevision:1})));
});
test('closing ends the read epoch, leaves an admitted mutation alone and never retries it',()=>{
 const c=context();assert(c.read(false));const oldRead=c._read;
 c.nativeStatisticsVisible=false;c.eligibilityChanged();
 assert(!c.eligible);assert.equal(c.currentFact,null);assert.equal(oldRead.running,false);
 assert(!c.finish(oldRead,0,frame()));assert.equal(c.currentFact,null);
 c.nativeStatisticsVisible=true;c.eligibilityChanged();
 assert(c.reading);assert.notEqual(c._read,oldRead);
 assert(c.finish(c._read,0,frame()));assert(c.currentFact);
 assert(c.requestChange('off',target(c)));const pending=c._pending;
 c.nativeStatisticsVisible=false;c.eligibilityChanged();
 assert(c.saving);assert.equal(c._pending,pending);assert(pending.running);
 assert(!c.read(false));
 assert(!c.finish(pending,2,''));assert.equal(c.error,'stats.unconfirmed');
 c.nativeStatisticsVisible=true;c.eligibilityChanged();
 assert(c.finish(c._read,0,frame()));assert.equal(c.error,'stats.unconfirmed');assert(!c.canSave);
 assert.equal(c._nativeOperationSerial,1);
});
test('global busy and uncertain states never admit a statistics write',()=>{
 for(const [key,value] of [['nativeActionRunning',true],['nativeOutcomeUnknown',true],
   ['nativeBatchBusy',true],['nativePending',{action:'connect'}],['nativeQuitting',true],
   ['nativeSnapshotFailed',true],['nativeRuntimeUnavailable',true],['nativeOwner',false]]) {
  const c=context();c[key]=value;
  assert(!c.requestChange('on',target(c)),key);assert.equal(c._nativeOperationSerial,0);
 }
 const c=context();c.nativeObservation.facts.managedTunCount=c.nativeObservation.facts.visibleTunCount=1;
 assert(!c.requestChange('on',target(c)));assert.equal(c._nativeOperationSerial,0);
});
function sectionContext() {
 const calls=[];
 const c=vm.createContext({canSave:true,_resetTarget:null,
   changeRequested:(action,reviewed)=>calls.push([action,{...reviewed}])});
 c.section=c;c.calls=calls;
 const buttons=['toggleButton','checkButton','reviewButton','cancelButton','confirmButton'];
 for(const key of buttons)c[key]={visible:true,enabled:true,activeFocus:false,forceActiveFocus(){
   for(const name of buttons)c[name].activeFocus=false;
   this.activeFocus=true;
 }};
 bind(c,section,'resetCurrent');bind(c,section,'focusTargets');
 c.resetReview={};
 const visible=section.match(/^    visible: (section\.resetCurrent)$/m);
 assert(visible);
 Object.defineProperty(c.resetReview,'visible',{get:()=>vm.runInContext(visible[1],c)});
 for(const name of ['matchesTarget','factTarget','toggleRecording','reviewReset','cancelReset','confirmReset'])loadMethod(c,section,name);
 for(const [name,initial] of [['active',true],['currentFact',{instanceId:'runtime',revision:2,since:100,enabled:true}]]) {
  const marker='  on'+name[0].toUpperCase()+name.slice(1)+'Changed: ';
  const handler=section.split('\n').find(line=>line.startsWith(marker));
  assert(handler,name);
  const script=new vm.Script(handler.slice(marker.length));
  let value=initial;
  Object.defineProperty(c,name,{get:()=>value,set:next=>{value=next;script.runInContext(c)}});
 }
 return c;
}
test('reset review rejects stale targets and Escape cancels without a write',()=>{
 for(const change of [{instanceId:'other'},{revision:3},{since:101}]) {
  const c=sectionContext();c.reviewReset();assert(c.cancelButton.activeFocus);
  c.currentFact={...c.currentFact,...change};assert(!c.resetReview.visible);
  c.confirmReset();assert.equal(c.calls.length,0);
 }
 const c=sectionContext();c.reviewReset();
 const oldFact=c.currentFact;
 c.active=false;c.currentFact=null;
 assert(!c.resetReview.visible);assert.equal(c._resetTarget,null);
 c.currentFact=oldFact;c.active=true;c.confirmReset();
 assert(!c.resetReview.visible);assert.equal(c.calls.length,0);
 c.reviewReset();c.currentFact=null;c.currentFact=oldFact;c.confirmReset();
 assert(!c.resetReview.visible);assert.equal(c.calls.length,0);
 c.reviewReset();
 const escape=section.match(/Keys\.onEscapePressed: (function\(event\) \{[\s\S]*?\n    \})/);
 assert(escape);const event={accepted:false};
 vm.runInContext('('+escape[1]+')',c)(event);
 assert(event.accepted);assert(c.reviewButton.activeFocus);assert(!c.resetReview.visible);assert.equal(c.calls.length,0);
 c.reviewReset();c.confirmReset();
 assert.deepEqual(c.calls,[['reset',{instanceId:'runtime',revision:2,since:100}]]);
 assert(c.reviewButton.activeFocus);assert(!c.resetReview.visible);
 c.reviewReset();c.toggleRecording();
 assert.deepEqual(c.calls[1],['off',{instanceId:'runtime',revision:2,since:100}]);
 assert(!c.resetReview.visible);
});
test('actual panel traversal places statistics focus and reset confirmation in order',()=>{
 const from=panel.indexOf('  function panelTabTargets()'),to=panel.indexOf('\n  function scrollPanelControlIntoView(',from);
 const code=panel.slice(from,to),names=Array.from(new Set(code.match(/\bnative[A-Z]\w*/g)));
 const ui=sectionContext();
 const c=vm.createContext({page:'settings',startupPrompt:{focusTargets:()=>[]},vless:{nativeOwner:true},bootstrapRequired:false,
   Qt:{BacktabFocusReason:1,TabFocusReason:2},recordedTrafficSetting:ui});c.root=c;
 for(const name of names)c[name]={focusTarget:name,count:0,visible:true,enabled:true,activeFocus:false};
 vm.runInContext(code,c);
 const stats=[ui.toggleButton,ui.checkButton,ui.reviewButton];
 let targets=Array.from(c.availablePanelTabTargets()),at=targets.indexOf(c.nativeDnsCloudflare);
 assert.deepEqual(targets.slice(at+1,at+4),stats);assert(!targets.includes(ui.cancelButton));
 ui.reviewReset();targets=Array.from(c.availablePanelTabTargets());
 assert.deepEqual(targets.slice(at+1,at+6),stats.concat([ui.cancelButton,ui.confirmButton]));
 const focusFrom=panel.indexOf('  function focusPanelControl('),focusTo=panel.indexOf('\n  function handlePanelControlKey(',focusFrom);
 let focused=null;for(const item of targets)item.forceActiveFocus=()=>{for(const t of targets)t.activeFocus=false;item.activeFocus=true;focused=item;};
 c.scrollPanelControlIntoView=()=>{};vm.runInContext(panel.slice(focusFrom,focusTo),c);
 assert(ui.cancelButton.activeFocus);assert(c.focusPanelControl(1));assert.equal(focused,ui.confirmButton);
 assert(c.focusPanelControl(-1));assert.equal(focused,ui.cancelButton);
 ui.toggleButton.enabled=false;assert(!Array.from(c.availablePanelTabTargets()).includes(ui.toggleButton));
 assert(panel.includes('onCheckRequested: vless.nativeStatistics.read(true)'));
 assert(panel.includes('vless.nativeStatistics.requestChange(action, target)'));
});
console.log('native statistics: '+count+' passed');
