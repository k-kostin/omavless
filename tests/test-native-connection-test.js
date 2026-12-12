// SPDX-License-Identifier: MIT
const assert=require('node:assert/strict'),fs=require('node:fs'),vm=require('node:vm');
const p=vm.createContext({});vm.runInContext(fs.readFileSync(__dirname+'/../plugin/NativeSnapshot.js','utf8'),p);
const context={instanceId:'instance',revision:7,generation:1};
const frame={api:'omavless.control',version:1,id:'test',ok:true,revision:7,result:{schemaVersion:1,scope:'current_route_https',https:true,observedIp:'203.0.113.7',elapsedMs:50,code:'ok',instanceId:'instance'}};
const parse=(f,c=context)=>p.connectionTest(JSON.stringify(f),c);
assert.equal(parse(frame).https,true);assert.equal(parse(frame).elapsedMs,50);
for(const change of [f=>f.result.observedIp='secret-token',f=>f.result.raw='secret-token',f=>f.result.scope='tun_verified',f=>f.result.elapsedMs=3001,f=>f.revision++,f=>f.result.instanceId='other',f=>f.result.https=false]){const f=structuredClone(frame);change(f);assert.equal(parse(f),null);}
const failed=structuredClone(frame);Object.assign(failed.result,{https:false,observedIp:null,code:'request_failed'});assert.equal(parse(failed).https,false);
assert.equal(p.connectionTest('secret-token',context),null);assert.equal(p.connectionTest(' '.repeat(2049),context),null);
const source=fs.readFileSync(__dirname+'/../plugin/NativeDiagnostics.qml','utf8');
const ipv6=structuredClone(frame);ipv6.result.observedIp='2001:db8::7';
assert.equal(parse(ipv6).observedIp,'2001:db8::7');
// The Rust collector validates address semantics before this renderer sees
// the reply. The UI also rejects unexpected markup and private raw text.
const markup=structuredClone(frame);markup.result.observedIp='<b>1.2.3.4</b>';
assert.equal(parse(markup),null);
const c=vm.createContext({NativeSnapshot:p,panelVisible:true,nativeCanAct:true,nativeSnapshot:{instanceId:'instance',revision:7},nativeTestGeneration:1,nativeTestResult:null,nativeTestStatus:'loading'});
for(const name of ['clearNativeTest','finishNativeConnectionTest']){const start=source.indexOf('  function '+name+'('),end=source.indexOf('\n  }',start)+4;vm.runInContext(source.slice(start,end),c);}
c.finishNativeConnectionTest(context,0,JSON.stringify(frame));assert.equal(c.nativeTestStatus,'ok');
c.clearNativeTest();c.finishNativeConnectionTest(context,0,JSON.stringify(frame));assert.equal(c.nativeTestResult,null);assert.equal(c.nativeTestStatus,'');
c.nativeTestGeneration=1;c.panelVisible=false;c.finishNativeConnectionTest(context,0,JSON.stringify(frame));assert.equal(c.nativeTestResult,null);
for(const change of [c=>c.nativeCanAct=false,c=>c.nativeSnapshot=null,c=>c.nativeSnapshot.revision++]) {
 c.nativeTestGeneration=1;c.panelVisible=true;c.nativeCanAct=true;c.nativeTestStatus='loading';
 c.nativeSnapshot={instanceId:'instance',revision:7};change(c);
 c.finishNativeConnectionTest(context,0,JSON.stringify(frame));
 assert.equal(c.nativeTestStatus,'unavailable','completed current request cannot remain loading');
 assert.equal(c.nativeTestResult,null);
}
c.nativeTestGeneration=2;c.nativeTestStatus='loading';
c.finishNativeConnectionTest(context,0,JSON.stringify(frame));assert.equal(c.nativeTestStatus,'loading','old generation must not overwrite new request');
assert(source.includes('property Timer watchdog: Timer'));assert(source.includes('nativeSnapshot.revision !== nativeTestFence.revision'));
const panel=fs.readFileSync(__dirname+'/../plugin/Panel.qml','utf8');assert(panel.includes('targets.splice(5, 0, nativeTestButton)'));assert(panel.includes('vless.showExitIp'));assert(panel.includes('root.textFor("native.test.scope")'));
assert(panel.slice(panel.indexOf('function panelTabTargets()'),panel.indexOf('function availablePanelTabTargets()')).includes('nativeExitIpSetting.focusTarget'));
const privacyRow=panel.slice(panel.indexOf('id: nativeExitIpSetting'),panel.indexOf('id: nativeExitIpSetting')+650);
assert(privacyRow.includes('root.setWidgetSetting("showExitIp", !vless.showExitIp, true)'));
assert(!privacyRow.includes('requestNativeAction'));
console.log('native connection test: parser/fences/privacy/UI PASS');
