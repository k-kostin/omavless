// SPDX-License-Identifier: MIT
const assert=require('node:assert/strict'),fs=require('node:fs'),vm=require('node:vm');
const source=fs.readFileSync(__dirname+'/../plugin/Panel.qml','utf8');
const calls=[];
const c=vm.createContext({nativeSelectedProfile:'selected',nativePowerProfileId:'last',nativePendingPowerTarget:null,
  nativeTransitionKind:'',coreComponentMissing:false,opened:true,nativeView:{connected:false,state:'disconnected',lastProfileId:'last',mode:'rule'},
  nativeCatalog:{profiles:[{id:'selected',name:'Editor selection',missing:false},{id:'last',name:'Last profile',missing:false}]},
  vless:{nativeOwner:true,nativeCanAct:true,nativeCanStop:true,nativeSnapshot:{instanceId:'owner',revision:2},
    requestNativeAction:(...args)=>{calls.push(args);return true},toggle:()=>{throw Error('legacy toggle')},disconnectAll:()=>{throw Error('legacy disconnect')}}});
c.root=c;
Object.defineProperty(c,'modalInputActive',{get:()=>c.nativePendingPowerTarget!==null});
const transitionAdmission=source.match(/readonly property bool nativeObservedTransitionStop: ([\s\S]*?)\n  \//)[1];
Object.defineProperty(c,'nativeObservedTransitionStop',{get:()=>vm.runInContext(transitionAdmission,c)});
function load(name,indent){const start=source.indexOf(indent+'function '+name+'('),end=source.indexOf('\n'+indent+'}',start)+indent.length+2;assert(start>=0);vm.runInContext(source.slice(start,end).replace(/\): string/g,')'),c);}
for(const name of ['nativeActivateProfile','nativePowerTarget','nativePowerAction','nativeToggleConnection','confirmNativePowerTarget']) load(name,'  ');
load('toggle','    ');load('down','    ');
assert.equal(c.toggle(),'ok');assert.deepEqual(calls.pop(),['connect','last','rule']);
c.nativeSelectedProfile='';assert.equal(c.toggle(),'ok');assert.deepEqual(calls.pop(),['connect','last','rule']);
c.nativePowerProfileId='';
assert.equal(c.toggle(),'ok: confirmation required');assert.equal(calls.length,0);
assert.equal(c.nativePendingPowerTarget.name,'Last profile');
assert.equal(c.toggle(),'error: native action unavailable');assert.equal(calls.length,0);
assert.equal(c.confirmNativePowerTarget(),true);assert.deepEqual(calls.pop(),['connect','last','rule']);
assert.equal(c.toggle(),'ok: confirmation required');
c.vless.nativeSnapshot.revision++;
assert.equal(c.confirmNativePowerTarget(),false);assert.equal(calls.length,0);
c.nativePowerProfileId='removed';
assert.equal(c.toggle(),'error: native action unavailable');assert.equal(calls.length,0);
c.nativeView.connected=true;assert.equal(c.toggle(),'ok');assert.deepEqual(calls.pop(),['disconnect','','']);
c.nativeView.connected=false;c.nativeView.state='unavailable';assert.equal(c.toggle(),'error: native action unavailable');assert.equal(calls.length,0);
assert.equal(c.down(),'ok');assert.deepEqual(calls.pop(),['disconnect','','']);
c.vless.nativeCanAct=false;assert.equal(c.toggle(),'error: native action unavailable');assert.equal(calls.length,0);
c.vless.requestNativeAction=()=>false;assert.equal(c.down(),'error: native action unavailable');
c.vless.nativeOwner=false;
assert.equal(c.toggle(),'error: native action unavailable');assert.equal(c.down(),'error: native action unavailable');
console.log('native IPC controls: profile identity, cold confirmation and recovery passed');

// Exercise the actual bar, text key, IPC and visible Stop entry points.
const barHandler=source.match(/onPressed: (function\(buttonCode\) \{[\s\S]*?\n    \})/)[1];
const textHandler=source.match(/onTextKey: (function\(t\) \{[\s\S]*?\n      \})/)[1];
const recovery=source.match(/id: nativeRecoveryDisconnect\n([\s\S]*?)\n          \}/)[1];
const recoveryStop=recovery.match(/readonly property bool recoveryStop: ([\s\S]*?)\n\s*text:/)[1];
const recoveryEnabled=recovery.match(/\n\s+enabled: ([\s\S]*?)\n\s*onClicked:/)[1];
const recoveryClick=recovery.match(/onClicked: (.*)/)[1];
Object.defineProperty(c,'recoveryStop',{get:()=>vm.runInContext(recoveryStop,c)});
Object.defineProperty(c,'enabled',{get:()=>vm.runInContext(recoveryEnabled,c)});
c.Qt={RightButton:2};c.open=()=>{};c.page='main';c.bootstrapRequired=false;
c.vless.nativeOwner=true;c.vless.nativeCanAct=true;c.vless.nativeCanStop=true;c.vless.nativeFactsCurrent=true;
c.vless.requestNativeAction=(...args)=>{calls.push(args);return true};
const stopPaths=[()=>c.toggle(),()=>vm.runInContext(`(${barHandler})(Qt.RightButton)`,c),
  ()=>vm.runInContext(`(${textHandler})("t")`,c),()=>vm.runInContext(recoveryClick,c)];
for(const transition of ['starting','reconnecting']) {
  c.nativeTransitionKind=c.nativeView.state=transition;
  for(const action of stopPaths) {
    calls.length=0;action();assert.deepEqual(calls,[['disconnect','','']]);
  }
}
for(const [kind,state,current,unknown,modal,explicitRecovery] of [
  ['starting','unavailable',false,false,false,true],['starting','starting',false,false,false,true],
  ['reconnecting','unavailable',false,false,false,true],['reconnecting','starting',true,false,false,true],
  ['reconnecting','reconnecting',true,true,false],['reconnecting','reconnecting',true,false,true],
  ['mode','reconnecting',true,false,false],['stopping','stopping',true,false,false],
  ['profileChange','reconnecting',true,false,false],
]) {
  c.nativeTransitionKind=kind;c.nativeView.state=state;c.vless.nativeFactsCurrent=current;
  c.vless.nativeOutcomeUnknown=unknown;c.nativePendingPowerTarget=modal?{}:null;
  // The explicit recovery button can use an independently usable snapshot.
  for(const [index,action] of stopPaths.entries()) {
    calls.length=0;action();assert.deepEqual(calls,explicitRecovery && index===3 ? [['disconnect','','']] : []);
  }
}
for(const transition of ['starting','reconnecting']) {
  c.nativeTransitionKind=c.nativeView.state=transition;c.vless.nativeFactsCurrent=false;
  c.vless.nativeCanStop=false;calls.length=0;stopPaths[3]();assert.deepEqual(calls,[]);
}
c.vless.nativeCanStop=true;
c.nativePendingPowerTarget=null;c.nativeTransitionKind='';c.nativeView.state='disconnected';
c.nativePowerProfileId='last';
let opens=0;c.open=()=>{opens++};calls.length=0;stopPaths[1]();
assert.equal(opens,1);assert.deepEqual(calls,[]);
console.log('native observed Stop: 8 exact shared dispatches, 4 explicit fallback dispatches, 34 refusals and Off bar open passed');

const profiles=fs.readFileSync(__dirname+'/../plugin/NativeProfiles.qml','utf8');
const s=vm.createContext({nativeOwner:true,nativeCanAct:true,nativeSnapshot:{profiles:[
  {id:'record-a',name:'Example',favorite:true,subscriptionId:''},
  {id:'record-b',name:'Duplicate',favorite:false,subscriptionId:'subscription-a'},
  {id:'record-c',name:'Duplicate',favorite:false,subscriptionId:'subscription-a'}]},
  profiles:[],findByUuid:()=>{throw Error('legacy lookup')},findByName:()=>{throw Error('legacy lookup')}});
for(const name of ['resolveTarget','countByName']) {
  const start=profiles.indexOf('  function '+name+'('),end=profiles.indexOf('\n  }',start)+4;
  assert(start>=0);vm.runInContext(profiles.slice(start,end),s);
}
assert.equal(s.resolveTarget('record-a').profile.name,'Example');
assert.equal(s.resolveTarget('Example').profile.uuid,'record-a');
assert.equal(s.resolveTarget('record-b').profile.managed,true);
assert.equal(s.resolveTarget('Duplicate').profile,null);
assert.equal(s.countByName('Duplicate'),2);
const privateTarget='https://private.invalid/password=not-a-real-secret';
assert.equal(s.resolveTarget(privateTarget).error,'no such profile');
assert(!JSON.stringify(s.resolveTarget(privateTarget)).includes(privateTarget));
assert.equal(s.resolveTarget('x'.repeat(161)).profile,null);
s.nativeCanAct=false;assert.equal(s.resolveTarget('record-a').profile,null);
s.nativeCanAct=true;s.nativeSnapshot=null;assert.equal(s.resolveTarget('record-a').profile,null);
s.nativeOwner=false;s.findByUuid=value=>value==='legacy'?{uuid:value}:null;
assert.equal(s.resolveTarget('legacy').profile,null);
console.log('native IPC profile resolution: 10 checks passed');

{
  const c=vm.createContext({vless:{nativeOwner:true,resolveTarget:()=>({profile:{uuid:'exact',name:'Original'}}),
    countByName:()=>0,startNativeEditor:()=>false,requestNativeProfileAction:()=>false,showNativeQr:()=> 'error.busy',
    get actionRejection(){throw Error('legacy rejection read');}}, textFor:key=>key});
  c.root=c;
  for (const name of ['edit','rename','qr']) {
    const start=source.indexOf('    function '+name+'('),end=source.indexOf('\n    }',start)+6;
    vm.runInContext(source.slice(start,end).replace(/: string/g,''),c);
  }
  assert.equal(c.edit('exact'),'error: native editor unavailable');
  assert.equal(c.rename('exact','Updated'),'error: native rename unavailable');
  assert.equal(c.qr('exact'),'error: error.busy');
  c.vless.startNativeEditor=profile=>profile.uuid==='exact';
  c.vless.requestNativeProfileAction=(action,id,name)=>action==='profile-rename'&&id==='exact'&&name==='Updated';
  c.vless.showNativeQr=profile=>profile.uuid==='exact'?'':'error.not_found';
  assert.equal(c.edit('exact'),'ok');
  assert.equal(c.rename('exact','Updated'),'ok');
  assert.equal(c.qr('exact'),'ok');
}
