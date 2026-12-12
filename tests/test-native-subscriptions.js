// SPDX-License-Identifier: MIT
const {bindNativeTransport,transportExited}=require('./native-action-transport-fixture.js');
// Execute actual Service and parser functions, no network/private fixture.
const assert=require('node:assert/strict'),fs=require('node:fs'),path=require('node:path'),vm=require('node:vm');
const source=fs.readFileSync(path.join(__dirname,'../plugin/Service.qml'),'utf8');
const subscriptions=fs.readFileSync(path.join(__dirname,'../plugin/NativeSubscriptions.qml'),'utf8');
{
  const panel = fs.readFileSync(path.join(__dirname,'../plugin/Panel.qml'),'utf8');
  const start = panel.indexOf('readonly property string subscriptionHint:');
  const end = panel.indexOf('\n\n', start);
  const hint = panel.slice(start, end).split('subscriptionHint:')[1].trim();
  const c = vm.createContext({vless:{nativeOwner:true,nativeSubscriptionCode:''},
    nativeSubscriptionStale:true,textFor:key=>key});
  assert.equal(vm.runInContext(hint,c),'native.subscription.stale');
  let dismissed = false, restored = null;
  c.vless.nativeSubscriptionDraft = {id:'record'};
  c.vless.cancelNativeSubscription = () => { c.vless.nativeSubscriptionDraft = null; };
  c.subscriptionPrompt = {nameValue:'Edited name',urlValue:'https://synthetic.invalid/edited',
    dismiss(){ dismissed = true; },restoreFields(...fields){ restored = fields; }};
  c.keyCatcher = {forceActiveFocus(){}};
  c.nativeSubscriptionRecovery = null;
  const a = panel.indexOf('  function recoverNativeSubscriptionEdits(');
  vm.runInContext(panel.slice(a,panel.indexOf('\n  }',a)+4),c);
  c.recoverNativeSubscriptionEdits();
  assert.equal(dismissed,true);
  assert.equal(c.nativeSubscriptionRecovery.id,'record');
  assert.equal(c.nativeSubscriptionRecovery.name,'Edited name');
  c.nativeSubscriptionStale = false;
  c.nativeSubscriptionCanRestore = false;
  c.recoverNativeSubscriptionEdits();
  assert.equal(restored,null);
  c.nativeSubscriptionCanRestore = true;
  c.recoverNativeSubscriptionEdits();
  assert.deepEqual(restored,['Edited name','https://synthetic.invalid/edited']);
  assert.equal(c.nativeSubscriptionRecovery,null);
}
const parser=vm.createContext({});vm.runInContext(fs.readFileSync(path.join(__dirname,'../plugin/NativeSnapshot.js'),'utf8'),parser);
const url='https://synthetic.invalid/private-token';
function frame(result){return JSON.stringify({api:'omavless.control',version:1,id:'synthetic',ok:true,revision:4,result});}
function context(){
  const c=vm.createContext({NativeSnapshot:parser,nativeOwner:true,nativeCanAct:true,nativeFactsCurrent:true,
    nativeSnapshot:{instanceId:'instance',revision:4,subscriptions:[{id:'record',name:'Synthetic'}]},
    nativePending:null,nativeActionRunning:false,nativeOutcomeUnknown:false,nativeActionCode:'',nativeActionProcess:{},
    nativeMetadataTransitionTimeout:{restart(){},stop(){}},
    nativeSubscriptionSuccessTimeout:{restart(){},stop(){}},
    nativeSubscriptionDraft:null,nativeSubscriptionLoading:false,nativeSubscriptionReadProcess:null,
    nativeSubscriptionReadComponent:{createObject:(_parent,properties)=>({...properties,running:false})},
    nativeSubscriptionCode:'',_nativeOperationSerial:0,backendPath:'/synthetic/backend.sh',ready:[],saved:0});
  bindNativeTransport(c,source);
  c.nativeSubscriptionReady=(...args)=>c.ready.push(args);c.nativeSubscriptionSaved=()=>c.saved++;
  for(const name of ['clearNativeSubscriptionResult','invalidateNativeSubscriptionResult','cancelNativeSubscription','startNativeSubscription','nativeSubscriptionCurrent','finishNativeSubscriptionRead',
    'requestNativeSubscriptionAction','finishNativeSubscriptionAction','reconcileNativeAction','acceptRefreshedNativeState','isValidName','submitCatalogAction']){
    const file=subscriptions.includes('  function '+name+'(')?subscriptions:source;
    const start=file.indexOf('  function '+name+'('),end=file.indexOf('\n  }',start)+4;assert(start>=0&&end>start,name);vm.runInContext(file.slice(start,end),c);
  }
  c.Qt={callLater:callback=>callback()};
  c.root=c;c.subscriptionActions=c;c.profileActions={finishNativeEditorAction(){}};c.submit=c.submitCatalogAction;c.nextSerial=()=>++c._nativeOperationSerial;c.nativeActionStdout={text:''};c.finishNativeEditorAction=()=>{};c.finishNativeRoutingAction=()=>{};c.refreshAfterChange=()=>{};
  const actionStart=source.indexOf('    id: nativeActionProcess');
  const handlerStart=source.indexOf('    onExited: function(exitCode) {',actionStart);
  const handlerEnd=source.indexOf('\n    }',handlerStart)+6;
  assert(handlerStart>actionStart&&handlerEnd>handlerStart);
  vm.runInContext('this.actionExited = '+source.slice(handlerStart,handlerEnd).replace('    onExited: ',''),c);
  return c;
}
let count=0;function test(name,f){try{f();count++;}catch(e){e.message=name+': '+e.message;throw e;}}
test('editor parser exact envelope bounds and no diagnostic projection',()=>{
  const raw=frame({name:'Synthetic',url});assert.equal(parser.parseSubscriptionEditor(raw,4).url,url);
  for(const mutate of [p=>p.result.extra='secret',p=>p.result.name='',p=>p.result.url='\ud800',p=>p.result.url='x'.repeat(8193),p=>p.result.url='я'.repeat(4097),p=>p.result.url='x\ny',p=>p.revision=5,p=>p.ok=false,p=>p.api='other']){
    const p=JSON.parse(raw);mutate(p);assert.equal(parser.parseSubscriptionEditor(JSON.stringify(p),4),null);
  }
  assert.equal(parser.parseSubscriptionEditor('private-token',4),null);
});
test('new add opens confirmation without dispatch, explicit confirmation uses private stdin',()=>{
  const c=context(),before=JSON.stringify(c.nativeSnapshot);assert(c.startNativeSubscription('','Synthetic',url,'clipboard'));
  assert.equal(c.nativePending,null);assert.equal(c.nativeSubscriptionReadProcess,null);assert.deepEqual(c.ready[0],['Synthetic',url,'clipboard',false]);
  assert(c.requestNativeSubscriptionAction('subscription-add','','Synthetic',url));
  assert.equal(c.actionTransport.request.input,'Synthetic\n'+url);assert.equal(c.actionTransport.request.command[2],'native-subscription-add');
  assert(!c.actionTransport.request.command.join(' ').includes('private-token'));assert.equal(JSON.stringify(c.nativeSnapshot),before);
});
test('existing edit reads fixed opaque id and updates original fenced target',()=>{
  const c=context();assert(c.startNativeSubscription('record','','','manual'));assert.equal(c.ready.length,0);
  assert.deepEqual(Array.from(c.nativeSubscriptionReadProcess.command),['bash','/synthetic/backend.sh','native-subscription-edit-input','record']);
  c.finishNativeSubscriptionRead({...c.nativeSubscriptionReadProcess.context},0,frame({name:'Synthetic',url}));assert.deepEqual(c.ready[0],['Synthetic',url,'manual',true]);
  assert(c.requestNativeSubscriptionAction('subscription-update','record','New',url));assert.equal(c.actionTransport.request.input,'record\nNew\n'+url);
});
test('cancel and replacement context invalidate late private read',()=>{
  const c=context();c.startNativeSubscription('record');const old={...c.nativeSubscriptionReadProcess.context};c.cancelNativeSubscription();c.finishNativeSubscriptionRead(old,0,frame({name:'Synthetic',url}));
  assert.equal(c.ready.length,0);assert.equal(c.nativeSubscriptionDraft,null);
  c.startNativeSubscription('record');c.finishNativeSubscriptionRead(old,0,frame({name:'Synthetic',url}));assert.equal(c.ready.length,0);
  const d=context();d.startNativeSubscription('record');const replaced={...d.nativeSubscriptionDraft};d.nativeSubscriptionDraft={};d.finishNativeSubscriptionRead(replaced,0,frame({name:'Synthetic',url}));assert.equal(d.ready.length,0);
});
test('instance/revision or unavailable ownership refuses stale edit read and save',()=>{
  for(const mutate of [c=>c.nativeSnapshot.revision++,c=>c.nativeSnapshot.instanceId='restart',c=>c.nativeCanAct=false]){
    const c=context();c.startNativeSubscription('record');mutate(c);c.finishNativeSubscriptionRead({...c.nativeSubscriptionReadProcess.context},0,frame({name:'Synthetic',url}));assert.equal(c.ready.length,0);assert.equal(c.nativeSubscriptionCode,'unavailable');
    const d=context();d.startNativeSubscription('','Synthetic',url);mutate(d);assert.equal(d.requestNativeSubscriptionAction('subscription-add','','Synthetic',url),false);assert.equal(d.nativePending,null);
  }
});
test('delete and refresh are fixed known-record operations, invalid framing refuses',()=>{
  for(const action of ['subscription-delete','subscription-refresh']){
    const c=context();assert.equal(c.requestNativeSubscriptionAction(action,'missing','',''),false);
    assert(c.requestNativeSubscriptionAction(action,'record','','',{id:'record',instanceId:'instance',revision:4}));assert.equal(c.actionTransport.request.input,'record');assert.equal(c.actionTransport.request.command[2],'native-'+action);
  }
  for(const [name,value] of [['','x'],['two\nlines',url],['x',''],['x','a\nb'],['x','я'.repeat(4097)]]){
    const c=context();c.startNativeSubscription('','Synthetic',url);assert.equal(c.requestNativeSubscriptionAction('subscription-add','',name,value),false);assert.equal(c.nativePending,null);
  }
});
test('refresh uses exact existing subscription id and rejects removed or unavailable targets',()=>{
  const c=context();c.nativeSnapshot.subscriptions.push({id:'second',name:'Synthetic'});
  assert(c.requestNativeSubscriptionAction('subscription-refresh','second','',''));
  assert.equal(c.actionTransport.request.input,'second');
  assert.equal(c.actionTransport.request.command[2],'native-subscription-refresh');
  assert.equal(c.actionTransport.request.revision,4);
  assert.equal(c.nativeSubscriptionDraft,null);assert.equal(c.ready.length,0);
  for(const [id,available] of [['removed',true],['record',false]]){
    const d=context();d.nativeCanAct=available;
    assert.equal(d.requestNativeSubscriptionAction('subscription-refresh',id,'',''),false);
    assert.equal(d.nativePending,null);assert.equal(d.nativeActionProcess.running,undefined);
  }
});
test('unknown exact retry preserves identity revision bytes; fixed exit74 is known rejection',()=>{
  for(const action of ['subscription-add','subscription-update','subscription-delete','subscription-refresh']){
    const c=context(),id=action==='subscription-add'?'':'record';if(action==='subscription-add'||action==='subscription-update')c.startNativeSubscription(id,'Synthetic',url);
    assert(c.requestNativeSubscriptionAction(action,id,'Synthetic',url,{id,instanceId:'instance',revision:4}));const saved=JSON.stringify(c.actionTransport.request);
    c.finishNativeSubscriptionAction({action:c.nativePending.action,instanceId:'instance'},null,true);c.nativeOutcomeUnknown=true;assert.equal(c.nativeSubscriptionCode,'unknown');
    transportExited(c);assert(c.reconcileNativeAction());assert.equal(JSON.stringify(c.actionTransport.request),saved);assert.equal(c.nativeActionProcess.stdinEnabled,true);
    const rejection=parser.parseActionExit('private-token',c.actionTransport.request,74);assert.equal(rejection.ok,false);assert.equal(rejection.code,'invalid_argument');
    c.finishNativeSubscriptionAction({action:c.nativePending.action,instanceId:'instance'},rejection,false);assert.equal(c.nativeSubscriptionCode,action==='subscription-refresh'?'refreshFailed':action==='subscription-delete'?'deleteFailed':'rejected');assert.equal(c.saved,0);
  }
});
test('delete confirmation requires its captured identity and revision',()=>{
  for(const fence of [undefined,{id:'other',instanceId:'instance',revision:4},{id:'record',instanceId:'old',revision:4},{id:'record',instanceId:'instance',revision:3}]) {
    const c=context();assert.equal(c.requestNativeSubscriptionAction('subscription-delete','record','','',fence),false);assert.equal(c.nativePending,null);assert.equal(c.nativeSubscriptionCode,'stale');
  }
});
test('copied read context accepts same token but mismatched token or fences never releases input',()=>{
  for(const mutate of [c=>c.token='old',c=>c.id='other',c=>c.instanceId='old',c=>c.revision++]) {
    const c=context();c.startNativeSubscription('record');const copied={...c.nativeSubscriptionDraft};mutate(copied);
    c.finishNativeSubscriptionRead(copied,0,frame({name:'Synthetic',url}));assert.equal(c.ready.length,0);
  }
});
test('reviewed unknown draft cannot start a new save under any refreshed revision',()=>{
  const c=context();c.startNativeSubscription('','Synthetic',url);c.requestNativeSubscriptionAction('subscription-add','','Synthetic',url);
  c.nativeActionStdout.text='';c.actionExited(73);assert(c.acceptRefreshedNativeState());assert.equal(c.nativePending,null);
  assert.equal(c.requestNativeSubscriptionAction('subscription-add','','Synthetic',url),false);assert.equal(c.nativePending,null);
  c.nativeSnapshot.revision++;assert.equal(c.requestNativeSubscriptionAction('subscription-add','','Synthetic',url),false);
});
test('dynamic read collector is destroyed after success failure and cancellation',()=>{
  const start=subscriptions.indexOf('id: nativeSubscriptionReadComponent'),from=subscriptions.indexOf('      onExited: function(code) {',start),to=subscriptions.indexOf('\n      }',from)+8;
  assert(from>start&&to>from);
  for(const code of [0,2])for(const cancelled of [false,true]) {
    const c=context();c.startNativeSubscription('record');c.context={...c.nativeSubscriptionDraft};c.output={text:frame({name:'Synthetic',url})};let destroyed=0;c.process={destroy:()=>destroyed++};
    if(cancelled)c.cancelNativeSubscription();
    vm.runInContext('this.readExited = '+subscriptions.slice(from,to).replace('      onExited: ',''),c);c.readExited(code);
    assert.equal(destroyed,1);assert.equal(c.nativeSubscriptionReadProcess,null);
    if(cancelled)assert.equal(c.ready.length,0);
  }
});
test('action response identity bounds and error message never become public UI code',()=>{
  const c=context();c.startNativeSubscription('','Synthetic',url);c.requestNativeSubscriptionAction('subscription-add','','Synthetic',url);
  const result={schemaVersion:1,instanceId:'instance',operationId:c.nativePending.operationId,action:'subscription-add',applied:true};
  assert(parser.parseAction(frame(result),c.actionTransport.request));result.instanceId='other';assert.equal(parser.parseAction(frame(result),c.actionTransport.request),null);
  const raw=JSON.stringify({api:'omavless.control',version:1,id:'synthetic',ok:false,revision:4,error:{code:'conflict',message:'private-token',retryable:false}});
  const parsed=parser.parseAction(raw,c.actionTransport.request);assert.equal(parsed.code,'conflict');assert(!JSON.stringify(parsed).includes('private-token'));
  c.finishNativeSubscriptionAction({action:c.nativePending.action,instanceId:'instance'},parsed,false);assert.equal(c.nativeSubscriptionCode,'rejected');
  c.finishNativeSubscriptionAction({action:c.nativePending.action,instanceId:'instance'},{ok:true},false);assert.equal(c.nativeSubscriptionDraft,null);assert.equal(c.saved,1);
});
test('actual process completion treats lost reply as pending, local74 as terminal refusal',()=>{
  for(const exit of [73,74]){
    const c=context();c.startNativeSubscription('','Synthetic',url);c.requestNativeSubscriptionAction('subscription-add','','Synthetic',url);
    const pending=c.actionTransport.request;c.nativeActionStdout.text='private-invalid-output';c.actionExited(exit);
    assert.equal(c.nativeOutcomeUnknown,exit===73);assert.equal(c.actionTransport.request,exit===73?pending:null);
    assert.equal(c.nativeSubscriptionCode,exit===73?'unknown':'rejected');assert(c.nativeSubscriptionDraft);
    assert(!JSON.stringify({code:c.nativeSubscriptionCode,action:c.nativeActionCode}).includes('private-invalid-output'));
  }
});
test('refresh transport error is contextual, not a core rejection, and raw response stays private',()=>{
  const c=context();c.requestNativeSubscriptionAction('subscription-refresh','record','','');
  c.nativeActionStdout.text=JSON.stringify({api:'omavless.control',version:1,id:'synthetic',ok:false,revision:4,
    error:{code:'subscription_unavailable',message:url,retryable:false}});
  const finish=c.finishNativeSubscriptionAction;
  c.finishNativeSubscriptionAction=(context,...args)=>{
    assert.deepEqual(Object.keys(context).sort(),['action','instanceId']);
    assert.equal(context.instanceId,'instance');
    finish(context,...args);
  };
  c.actionExited(1);
  assert.equal(c.nativeSubscriptionCode,'fetchFailed');assert.equal(c.nativeActionCode,'');
  assert.equal(c.nativePending,null);assert.equal(c.nativeOutcomeUnknown,false);assert.equal(c.saved,0);
  assert(!JSON.stringify({code:c.nativeSubscriptionCode,action:c.nativeActionCode}).includes('private-token'));
});
test('refresh and deletion errors never suggest reopening the editor and recovery stays global',()=>{
  for(const action of ['subscription-refresh','subscription-delete'])for(const code of ['conflict','manual_recovery_required']){
    const c=context();c.requestNativeSubscriptionAction(action,'record','','',{id:'record',instanceId:'instance',revision:4});
    c.nativeActionStdout.text=JSON.stringify({api:'omavless.control',version:1,id:'synthetic',ok:false,revision:4,
      error:{code,message:url,retryable:false}});
    c.actionExited(1);assert.equal(c.nativeSubscriptionCode,action==='subscription-refresh'?'refreshFailed':'deleteFailed');
    assert.equal(c.nativeActionCode,code==='manual_recovery_required'?code:'');
  }
});
test('ordinary subscription failure is not styled as a fatal VPN failure on the main page',()=>{
  const panel=fs.readFileSync(path.join(__dirname,'../plugin/Panel.qml'),'utf8');
  const line=panel.split('\n').find(line=>line.includes('visible: vless.nativeSubscriptionCode !== ""'));
  assert(line && line.includes('color: vless.nativeSubscriptionCode === "unknown" ? root.urgent : root.dim'));
  assert(line.includes('wrapMode: Text.Wrap'));
});
test('ordinary subscription refusal gives an EN/RU profile count and safe reasons',()=>{
  const c=context();
  assert(c.requestNativeSubscriptionAction('subscription-refresh','record','',''));
  c.nativeActionStdout.text=JSON.stringify({api:'omavless.control',version:1,id:'synthetic',ok:false,revision:4,
    error:{code:'invalid_argument',message:url,retryable:false,details:{importReasons:{unsupported_field:35,unsupported_option:1}}}});
  c.actionExited(1);
  const panel=fs.readFileSync(path.join(__dirname,'../plugin/Panel.qml'),'utf8');
  const start=panel.indexOf('  function nativeSubscriptionResultText(');
  vm.runInContext(panel.slice(start,panel.indexOf('\n  }',start)+4),c);
  c.I18n=require('../plugin/I18n.js');
  c.vless=c;
  c.textFor=(key,values)=>c.I18n.translate(key,c.uiLocale,values);
  for(const [locale,total,fields,options] of [
    ['en','Rejected profiles — 36','Profiles with unsupported fields — 35','Profiles with unsupported connection options — 1'],
    ['ru','Отклонено профилей — 36','Профили с неподдерживаемыми параметрами — 35','Профили с неподдерживаемыми настройками подключения — 1']]){
    c.uiLocale=locale;
    const message=c.nativeSubscriptionResultText();
    for(const text of [total,fields,options])assert(message.includes(text),text);
    assert(!message.includes(url));
    assert(!message.includes('invalid_argument'));
  }
  assert.equal(c.nativeSnapshot.revision,4);
  assert.equal(c.saved,0);
});
test('private confirmation explanation has full width below URL controls',()=>{
  const prompt=fs.readFileSync(path.join(__dirname,'../plugin/SubscriptionPrompt.qml'),'utf8');
  const hint=prompt.match(/PlainText\s*\{\s*id: privateHint[\s\S]*?\n        \}/);
  assert(hint,'named full-width private hint');
  assert(hint[0].includes('width: parent.width'));
  assert(!hint[0].includes('Layout.fillWidth'));
  assert(prompt.indexOf('id: privateHint')>prompt.indexOf('id: pasteUrl'));
});
test('new editor and changed owner or revision cannot inherit prior import reasons',()=>{
  const c=context();
  c.nativeSubscriptionReasons={unsupported_field:1};c.nativeSubscriptionSummary={accepted:2};
  assert(c.startNativeSubscription('record'));
  assert.equal(c.nativeSubscriptionReasons,null);assert.equal(c.nativeSubscriptionSummary,null);
  c.finishNativeSubscriptionRead({...c.nativeSubscriptionDraft},1,'synthetic-private');
  assert.equal(c.nativeSubscriptionCode,'unavailable');assert.equal(c.nativeSubscriptionReasons,null);
  const pending=context();pending.nativeSubscriptionSummary={accepted:2,skipped:1};
  pending._nativeSubscriptionResultFence={instanceId:'instance',revision:5};
  pending.invalidateNativeSubscriptionResult();assert(pending.nativeSubscriptionSummary);
  pending.nativeSnapshot.revision=5;pending.invalidateNativeSubscriptionResult();assert(pending.nativeSubscriptionSummary);
  for(const change of [d=>d.nativeSnapshot.instanceId='replacement',d=>d.nativeSnapshot.revision=5,d=>d.nativeOwner=false]) {
    const d=context();d.nativeSubscriptionReasons={invalid_profile:1};
    d._nativeSubscriptionResultFence={instanceId:'instance',revision:4};
    change(d);d.invalidateNativeSubscriptionResult();assert.equal(d.nativeSubscriptionReasons,null);
  }
});
console.log('native subscriptions: '+count+' passed');
