// SPDX-License-Identifier: MIT
const assert = require('node:assert/strict'), fs = require('node:fs'), vm = require('node:vm');
const parser = vm.createContext({});
vm.runInContext(fs.readFileSync(__dirname + '/../plugin/NativeSnapshot.js', 'utf8'), parser);
const source = fs.readFileSync(__dirname + '/../plugin/Service.qml', 'utf8');
const fixture = () => ({schemaVersion:1, clipboardReadAvailable:true, clipboardWriteAvailable:true, filePicker:'zenity', configEditorAvailable:true, qrEncoderAvailable:true, gtk4FallbackAvailable:false});
let count=0;
function test(name, fn) { try { fn(); count++; } catch(e) { e.message=name+': '+e.message; throw e; } }
test('all three supported pickers and missing helpers',()=>{
 for (const filePicker of ['zenity','kdialog','yad',null]) {
  const f=fixture(); f.filePicker=filePicker; f.configEditorAvailable=false; f.qrEncoderAvailable=false;
  const value=parser.desktopCapabilities(JSON.stringify(f)); assert(value); assert.equal(value.filePicker,filePicker); assert.equal(value.configEditorAvailable,false);
 }
});
test('strict schema, unknown provider and no fabricated fallback',()=>{
 for(const [key,value] of [['schemaVersion',2],['filePicker','gtk4'],['configEditorAvailable','yes'],['qrEncoderAvailable',1],['gtk4FallbackAvailable',true],['clipboardWriteAvailable',null],['path','private-secret']]) {
  const f=fixture(); f[key]=value; assert.equal(parser.desktopCapabilities(JSON.stringify(f)),null);
 }
 for(const key of Object.keys(fixture())) { const f=fixture(); delete f[key]; assert.equal(parser.desktopCapabilities(JSON.stringify(f)),null); }
});
test('clipboard input and output availability remain independent in the UI projection',()=>{
 for(const read of [true,false])for(const write of [true,false]) {
  const value=parser.desktopCapabilities(JSON.stringify({...fixture(),clipboardReadAvailable:read,clipboardWriteAvailable:write}));
  assert.equal(value.clipboardReadAvailable,read);assert.equal(value.clipboardWriteAvailable,write);
 }
 assert.equal(parser.desktopCapabilities(JSON.stringify({...fixture(),clipboardReadAvailable:'true'})),null);
});
test('malformed duplicate bounded nested and private input rejected',()=>{
 const raw=JSON.stringify(fixture());
 for(const value of ['',raw.replace('{','{"schemaVersion":1,'),raw+'{}','x'.repeat(2049),'private-secret',raw.replace('true','{"private":"secret"}'),raw.replace('schemaVersion','schema\\u0056ersion')]) assert.equal(parser.desktopCapabilities(value),null);
});
function context() {
 const c=vm.createContext({NativeSnapshot:parser,nativeOwner:true,panelVisible:true,nativeDesktopLoading:false,nativeDesktopCapabilities:null,_nativeDesktopRead:null,_nativeDesktopGeneration:0,backendPath:'/synthetic/backend.sh',nativeDesktopComponent:{createObject:(_,p)=>({...p})}}); c.root=c;
 for(const name of ['refreshNativeDesktopCapabilities','finishNativeDesktopCapabilities','completeNativeDesktopRead']) {
  const start=source.indexOf('  function '+name+'('), end=source.indexOf('\n  }',start)+4; assert(start>=0); vm.runInContext(source.slice(start,end),c);
 } return c;
}
test('fixed read-only launcher and refresh clears prior inventory',()=>{
 const c=context(); c.nativeDesktopCapabilities=fixture(); assert(c.refreshNativeDesktopCapabilities()); assert.equal(c.nativeDesktopCapabilities,null);
 assert.equal(c._nativeDesktopRead.command.join('|'),'bash|/synthetic/backend.sh|native-desktop-capabilities'); assert(c.nativeDesktopLoading);
 assert(c.finishNativeDesktopCapabilities(1,0,JSON.stringify(fixture()))); assert(!c.nativeDesktopLoading);
});
test('closed or changed ownership, stale generation and error fail closed',()=>{
 for(const change of [c=>c.panelVisible=false,c=>c.nativeOwner=false,c=>c._nativeDesktopGeneration++]) { const c=context(); change(c); assert(!c.finishNativeDesktopCapabilities(0,0,JSON.stringify(fixture()))); assert.equal(c.nativeDesktopCapabilities,null); }
 const c=context(); assert(!c.finishNativeDesktopCapabilities(0,1,JSON.stringify(fixture()))); assert(!c.finishNativeDesktopCapabilities(0,0,'private-secret'));
 for(const change of [c=>c.panelVisible=false,c=>c.nativeOwner=false,c=>c.nativeDesktopLoading=true]) { const c=context(); change(c); assert(!c.refreshNativeDesktopCapabilities()); }
});
test('close/reopen retires pending read, rejects stale data and allows fresh read',()=>{
 const c=context(); assert(c.refreshNativeDesktopCapabilities()); const old=c._nativeDesktopRead;
 // Closing invalidates generation and stops the process, but keeps admission
 // busy until that exact process delivers onExited.
 c.panelVisible=false; c._nativeDesktopGeneration++; c.nativeDesktopCapabilities=null; old.running=false;
 c.panelVisible=true; assert(!c.refreshNativeDesktopCapabilities());
 assert(!c.completeNativeDesktopRead(old,1,0,JSON.stringify(fixture())));
 assert.equal(c.nativeDesktopCapabilities,null); assert(!c.nativeDesktopLoading);
 assert(c.refreshNativeDesktopCapabilities()); const current=c._nativeDesktopRead;
 assert(!c.completeNativeDesktopRead(old,1,0,JSON.stringify(fixture())));
 assert.equal(c._nativeDesktopRead,current); assert(c.nativeDesktopLoading);
 assert(c.completeNativeDesktopRead(current,3,0,JSON.stringify(fixture())));
 assert(c.nativeDesktopCapabilities); assert(!c.nativeDesktopLoading);
});
test('old controls, explicit clipboard actions, focus and watchdog contract',()=>{
 const panel=fs.readFileSync(__dirname+'/../plugin/Panel.qml','utf8'), launcher=fs.readFileSync(__dirname+'/../backend.sh','utf8');
 for(const id of ['nativeFileImportRow','nativeProfileEditorRow','nativeQrExportRow']) assert(panel.includes(id+'.focusTarget'));
 assert(panel.includes('vless.refreshNativeDesktopCapabilities()\n    return true'));
 assert(panel.includes('onAction: vless.copyText(root.qrEncoderInstallCommand)'));
 assert(launcher.includes('exec omavless desktop capabilities'));
 const component=source.slice(source.indexOf('id: nativeDesktopComponent'),source.indexOf('function copyNativeConfigurationReport'));
 assert(component.includes('property Timer timeout: Timer')); assert(component.includes('timedOut ? -1 : code'));
 assert(!component.includes('coreSetup')); assert(!component.includes('console.'));
});
test('startup stored preference rendering is EN/RU, read-only and identity-free',()=>{
 const panel=fs.readFileSync(__dirname+'/../plugin/Panel.qml','utf8');
 const i18n=require('../plugin/I18n.js');
 const start=panel.indexOf('  function nativeStartupSummaryText('),end=panel.indexOf('\n  }',start)+4;
 for(const locale of ['en','ru']) {
  const c=vm.createContext({vless:{nativeOwner:true,nativeSnapshotFailed:false,nativeSnapshot:{startup:{configured:true,enabled:false,target:'last',mode:'rule'}}},textFor:(key,values)=>i18n.translate(key,locale,values||{})});
  vm.runInContext(panel.slice(start,end),c);
  assert.equal(c.nativeStartupSummaryText(),i18n.translate('startup.off',locale));
  c.vless.nativeSnapshot.startup.configured=false;
  assert.equal(c.nativeStartupSummaryText(),i18n.translate('native.startup.unconfigured',locale));
  c.vless.nativeSnapshot.startup.configured=true; c.vless.nativeSnapshot.startup.enabled=true;
  for(const target of ['last','profile']) for(const mode of ['rule','global']) {
   Object.assign(c.vless.nativeSnapshot.startup,{target,mode});
   const value=c.nativeStartupSummaryText();
   assert.equal(value,i18n.translate('startup.summary',locale,{target:i18n.translate(target==='last'?'startup.last_used':'native.startup.specific',locale),mode:i18n.translate(mode==='rule'?'mode.routing':'mode.full_vpn',locale)}));
  }
  c.vless.nativeSnapshotFailed=true; assert.equal(c.nativeStartupSummaryText(),i18n.translate('native.startup.unavailable',locale));
  c.vless.nativeSnapshotFailed=false; c.vless.nativeSnapshot=null; assert.equal(c.nativeStartupSummaryText(),i18n.translate('native.startup.unavailable',locale));
 }
 const fn=panel.slice(start,end); assert(!fn.includes('profileId')); assert(!fn.includes('.name')); assert(!fn.includes('requestNativeAction'));
 const row=panel.slice(panel.indexOf('id: nativeStartupSummaryRow'),panel.indexOf('id: nativeStartupSummaryRow')+400);
 assert(row.includes('actionVisible: vless.nativeStartupAvailable')); assert(row.includes('native.startup.scope'));
 assert(panel.includes('property bool actionVisible: true'));
 assert(panel.includes('focusable: settingRow.actionEnabled && settingRow.actionVisible'));
 assert(panel.includes('text: settingRow.description')); // Existing PlainText sink.
});
console.log(`${count} native Settings readiness tests passed`);
