// SPDX-License-Identifier: MIT
const assert=require('node:assert/strict'),fs=require('node:fs'),vm=require('node:vm');
const source=fs.readFileSync(__dirname+'/../plugin/Panel.qml','utf8');
const calls=[];
const c=vm.createContext({nativeSelectedProfile:'selected',nativePowerProfileId:'last',nativePendingPowerTarget:null,
  nativeTransitionKind:'',coreComponentMissing:false,opened:true,nativeView:{connected:false,state:'disconnected',lastProfileId:'last',mode:'rule',
  profiles:[{id:'selected',name:'Editor selection',missing:false},{id:'last',name:'Last profile',missing:false}]},
  vless:{nativeOwner:true,nativeCanAct:true,nativeCanStop:true,nativeSnapshot:{instanceId:'owner',revision:2},
    requestNativeAction:(...args)=>{calls.push(args);return true},toggle:()=>{throw Error('legacy toggle')},disconnectAll:()=>{throw Error('legacy disconnect')}}});
c.root=c;
Object.defineProperty(c,'modalInputActive',{get:()=>c.nativePendingPowerTarget!==null});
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
c.vless.nativeOwner=false;c.vless.toggle=()=>true;c.vless.disconnectAll=()=>true;
assert.equal(c.toggle(),'ok');assert.equal(c.down(),'ok');
console.log('native IPC controls: profile identity, cold confirmation and recovery passed');

const service=fs.readFileSync(__dirname+'/../plugin/Service.qml','utf8');
const s=vm.createContext({nativeOwner:true,nativeCanAct:true,nativeSnapshot:{profiles:[
  {id:'record-a',name:'Example',favorite:true,subscriptionId:''},
  {id:'record-b',name:'Duplicate',favorite:false,subscriptionId:'subscription-a'},
  {id:'record-c',name:'Duplicate',favorite:false,subscriptionId:'subscription-a'}]},
  profiles:[],findByUuid:()=>{throw Error('legacy lookup')},findByName:()=>{throw Error('legacy lookup')}});
for(const name of ['resolveTarget','countByName']) {
  const start=service.indexOf('  function '+name+'('),end=service.indexOf('\n  }',start)+4;
  assert(start>=0);vm.runInContext(service.slice(start,end),s);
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
assert.equal(s.resolveTarget('legacy').profile.uuid,'legacy');
console.log('native IPC profile resolution: 10 checks passed');

{
  const c=vm.createContext({vless:{nativeOwner:true,resolveTarget:()=>({profile:{uuid:'exact',name:'Original'}}),
    countByName:()=>0,editConfig:()=>false,renameConfig:()=>false,showQr:()=> 'error.busy',
    get actionRejection(){throw Error('legacy rejection read');}}, textFor:key=>key});
  c.root=c;
  for (const name of ['edit','rename','qr']) {
    const start=source.indexOf('    function '+name+'('),end=source.indexOf('\n    }',start)+6;
    vm.runInContext(source.slice(start,end).replace(/: string/g,''),c);
  }
  assert.equal(c.edit('exact'),'error: native editor unavailable');
  assert.equal(c.rename('exact','Updated'),'error: native rename unavailable');
  assert.equal(c.qr('exact'),'error: error.busy');
  c.vless.editConfig=(profile)=>profile.uuid==='exact';
  c.vless.renameConfig=(profile,name)=>profile.uuid==='exact'&&name==='Updated';
  c.vless.showQr=(profile)=>profile.uuid==='exact'?'':'error.not_found';
  assert.equal(c.edit('exact'),'ok');
  assert.equal(c.rename('exact','Updated'),'ok');
  assert.equal(c.qr('exact'),'ok');
}
