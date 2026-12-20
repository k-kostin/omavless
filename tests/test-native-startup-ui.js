// SPDX-License-Identifier: MIT
const {bindNativeTransport,transportExited}=require('./native-action-transport-fixture.js');
const fs=require('node:fs'),vm=require('node:vm'),assert=require('node:assert/strict');
const source=fs.readFileSync(__dirname+'/../plugin/Service.qml','utf8');
const panel=fs.readFileSync(__dirname+'/../plugin/Panel.qml','utf8');
const parser=vm.createContext({});vm.runInContext(fs.readFileSync(__dirname+'/../plugin/NativeSnapshot.js','utf8'),parser);
const id='00000000-0000-4000-8000-000000000001';
const fence={instanceId:'instance',revision:7};
const frame=()=>({api:'omavless.control',version:1,id:'test',ok:true,revision:7,
 result:{runtimeOwnership:true,mutations:true,methods:['system.hello','startup.configure']}});
function context(){
 const c=vm.createContext({NativeSnapshot:parser,nativeOwner:true,nativeCanAct:true,nativeFactsCurrent:true,nativeStartupSettingsVisible:true,
  nativeStartupAvailable:true,nativeStartupCapability:null,nativeSnapshot:{...fence,desired:{connected:true,mode:'global'},
  startup:{enabled:false,target:'last',profileId:'',mode:'rule'},profiles:[{id,name:'Private <unchanged>',missing:false}]},
  _nativeOperationSerial:0,backendPath:'/synthetic/backend.sh',nativeActionProcess:{},nativeActionRunning:false,nativePending:null,nativeActionCode:'',nativeOutcomeUnknown:false});
 bindNativeTransport(c,source);
 c.root=c;
 for(const name of ['requestNativeStartup','reconcileNativeAction','finishNativeStartupCapability']){
  const start=source.indexOf('  function '+name+'('),end=source.indexOf('\n  }',start)+4;assert(start>=0);vm.runInContext(source.slice(start,end),c)
 }return c;
}
let count=0;function test(name,f){try{f();count++}catch(e){e.message=name+': '+e.message;throw e}}
test('capability projection is bounded and version/revision gated',()=>{
 assert(parser.startupCapability(JSON.stringify(frame()),fence).available);
 const full=frame();full.result=require('./fixtures/native_product_capabilities.json');
 assert(parser.startupCapability(JSON.stringify(full),fence).available);
 for(const mutate of [p=>p.version=2,p=>p.revision++,p=>p.result.extra=true,p=>p.result.methods.push('startup.configure'),
  p=>p.result.methods=['https://private.invalid/key'],p=>p.result.methods=new Array(129).fill('x'),p=>p.result.mutations='true']){
  const p=frame();mutate(p);assert.equal(parser.startupCapability(JSON.stringify(p),fence),null)
 }
 for(const mutate of [p=>p.result.methods=[],p=>p.result.mutations=false,p=>p.result.runtimeOwnership=false]){
  const p=frame();mutate(p);assert.equal(parser.startupCapability(JSON.stringify(p),fence).available,false)
 }
 assert.equal(parser.startupCapability('x'.repeat(16385),fence),null);
});
test('native save uses fixed stdin and leaves current/saved state untouched',()=>{
 const c=context(),before=JSON.stringify(c.nativeSnapshot);
 assert(c.requestNativeStartup(true,'profile',id,'rule'));
 assert.equal(c.nativePending.action,'startup-configure');assert.equal(c.actionTransport.request.input,'on\nprofile\n'+id+'\nrule');
 assert.equal(c.actionTransport.request.command[2],'native-startup-configure');assert(!c.actionTransport.request.command.includes(id));
 assert.equal(JSON.stringify(c.nativeSnapshot),before);assert(c.nativeActionProcess.stdinEnabled);
 const pending=JSON.stringify(c.actionTransport.request);transportExited(c);c.nativeActionRunning=false;assert(c.reconcileNativeAction());assert.equal(JSON.stringify(c.actionTransport.request),pending);
});
test('invalid, missing and unavailable requests do not dispatch',()=>{
 for(const args of [[true,'bad',id,'rule'],[true,'profile','missing','rule'],[true,'last','', 'direct'],['on','last','','rule']]){
  const c=context();assert(!c.requestNativeStartup(...args));assert.equal(c.nativePending,null)
 }
 const c=context();c.nativeStartupAvailable=false;assert(!c.requestNativeStartup(false,'last','','rule'));assert.equal(c.nativePending,null);
 for(const invalidate of [c=>c.nativeSnapshot=null,c=>c.nativeOutcomeUnknown=true]) {
  const stale=context();invalidate(stale);
  assert(!stale.requestNativeStartup(false,'last','','rule'));
  assert.equal(stale.nativePending,null);
  assert.equal(stale.nativeActionProcess.running,undefined);
 }
});
test('last selection clears hidden profile; disabling can retain a missing record',()=>{
 const c=context();assert(c.requestNativeStartup(false,'last',id,'global'));assert.equal(c.actionTransport.request.input,'off\nlast\n\nglobal');
 transportExited(c);c.nativePending=null;c.nativeSnapshot.profiles=[];assert(c.requestNativeStartup(false,'profile',id,'rule'));
 assert(!c.requestNativeStartup(true,'profile',id,'rule'));
});
test('Last requires an actual available server and a saved incompatible row never dispatches',()=>{
 for(const issue of ['unsupported_field','unsupported_option','unsupported_transport','unsupported_protocol']){
  const c=context();
  c.nativeSnapshot.lastProfileId=id;
  c.nativeSnapshot.profiles[0].compatibilityIssue=issue;
  assert.equal(c.requestNativeStartup(true,'last','','rule'),false);
  assert.equal(c.requestNativeStartup(true,'profile',id,'rule'),false);
  assert.equal(c.nativePending,null);
 }
 const c=context();
 assert.equal(c.requestNativeStartup(true,'last','','rule'),false);
 c.nativeSnapshot.lastProfileId=id;
 assert(c.requestNativeStartup(true,'last','','rule'));
});
test('closed, stale and failed capability reads never enable controls',()=>{
 for(const change of [c=>c.nativeStartupSettingsVisible=false,c=>c.nativeFactsCurrent=false,c=>c.nativeSnapshot=null,c=>c.nativeSnapshot.instanceId='other',c=>c.nativeSnapshot.revision++]){
  const c=context();change(c);c.finishNativeStartupCapability(fence,0,JSON.stringify(frame()));assert.equal(c.nativeStartupCapability,null)
 }
 const c=context();c.finishNativeStartupCapability(fence,1,'private raw failure');assert.equal(c.nativeStartupCapability,null);
});
test('success and local rejection use existing exact action outcome fence',()=>{
 const c=context();c.requestNativeStartup(false,'last','','rule');
 const pending=c.actionTransport.request;
 const p={api:'omavless.control',version:1,id:'test',ok:true,revision:8,result:{schemaVersion:1,instanceId:pending.instanceId,
  operationId:pending.operationId,action:'startup-configure',applied:true}};
 assert(parser.parseAction(JSON.stringify(p),pending).ok);p.result.instanceId='other';assert.equal(parser.parseAction(JSON.stringify(p),pending),null);
 assert.equal(parser.parseActionExit('',pending,74).code,'invalid_argument');
});
test('inline startup toggle uses native metadata, focus and localized scope',()=>{
 assert(panel.includes('busy: !vless.nativeStartupAvailable'));
 assert(panel.includes('startupPrompt.focusTarget'));
 assert(panel.includes('startupPrompt.focusTargets()'));
 const prompt=fs.readFileSync(__dirname+'/../plugin/StartupPrompt.qml','utf8');
 assert(!/\bnativeContext\b/.test(prompt));
 assert(prompt.includes('prompt.textFor("native.startup.prompt_help")'));
 const warning=prompt.match(/visible: (prompt\.enabledChoice && prompt\.applicationStartup !== "on")/)[1];
 for(const enabledChoice of [false,true]) for(const applicationStartup of ['on','off','not_checked'])
  assert.equal(vm.runInNewContext(warning,{prompt:{enabledChoice,applicationStartup}}),enabledChoice&&applicationStartup!=='on');
 const i18n=require('../plugin/I18n.js');for(const locale of ['en','ru'])for(const key of ['native.startup.configure_scope','native.startup.prompt_help']){
  const value=i18n.translate(key,locale);assert(value&&!value.includes('Missing translation'));assert(value.length<=512)
 }
});
console.log(`${count} native startup UI checks passed`);

{
 const qml=fs.readFileSync(__dirname+'/../plugin/StartupPrompt.qml','utf8');
 const changes=[];
 const c=vm.createContext({startup:{enabled:false,target:'profile',profileId:id,mode:'rule'},
   busy:true,enabledChoice:false,routingAvailable:false,confirmed:(...args)=>changes.push(args)});
 vm.runInContext(qml.slice(qml.indexOf('function toggle()'),qml.indexOf('function dismiss()'))+
   qml.match(/function dismiss\(\) [^\n]+/)[0],c);
 c.toggle();
 assert.equal(c.enabledChoice,false);
 c.busy=false;
 c.toggle();
 assert.equal(c.enabledChoice,true);
 assert.equal(c.profileChoice,id);
 assert.equal(c.modeChoice,'global');
 c.dismiss();
 assert.equal(c.enabledChoice,false);
 assert.deepEqual(changes,[]);
 c.startup.enabled=true;
 c.openWith(c.startup);
 c.profileChoice='unsaved';
 c.toggle();
 assert.deepEqual(changes,[[false,'profile',id,'rule']]);

 const list={contentItem:{},contentHeight:400,height:100,contentY:0};
 const row={parent:list.contentItem,height:20,mapToItem(){return {y:this.y}}};
 const focus=vm.createContext({activeFocus:true,profileList:list,NativePresentation:{},row});
 vm.runInContext(fs.readFileSync(__dirname+'/../plugin/NativePresentation.js','utf8'),focus);
 focus.NativePresentation.revealPromptControl=focus.revealPromptControl;
 const handler=qml.split('id: profileChoices')[1].match(/onActiveFocusChanged: (.+)/)[1];
 for(const [y,expected] of [[380,300],[310,300],[20,20]]){
   row.y=y;
   vm.runInContext('(function(){'+handler+'}).call(row)',focus);
   assert.equal(list.contentY,expected);
 }
}
