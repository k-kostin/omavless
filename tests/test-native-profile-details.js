// SPDX-License-Identifier: MIT
const fs=require('node:fs'),vm=require('node:vm'),assert=require('node:assert/strict');
const parser=vm.createContext({});vm.runInContext(fs.readFileSync(__dirname+'/../plugin/NativeSnapshot.js','utf8'),parser);
const source=fs.readFileSync(__dirname+'/../plugin/NativeProfiles.qml','utf8');
const details=()=>({version:1,name:'Synthetic',protocol:'vless',server:'server.invalid:443',transport:'tcp',security:'tls',sni:'tls.invalid'});
const frame=(d=details(),revision=7)=>JSON.stringify({api:'omavless.control',version:1,id:'details',ok:true,revision,result:d});
let count=0;function test(name,fn){try{fn();count++}catch(e){e.message=name+': '+e.message;throw e}}
test('explicit bounded metadata shape with no credentials',()=>{const d=parser.parseProfileDetails(frame(),7);assert(d);assert.equal(d.server,'server.invalid:443');assert.equal(d.uri,undefined);assert.equal(d.address,undefined)});
test('native details retain only selected WG/AWG display facts',()=>{
 for(const protocol of ['wireguard','amneziawg']) {
  const d=parser.parseProfileDetails(frame({...details(),protocol,transport:'udp',security:'wireguard',sni:''}),7);
  assert(d);assert.equal(d.protocol,protocol);assert.equal(d.transport,'udp');assert.equal(d.security,'wireguard');
  assert.equal(d.privateKey,undefined);assert.equal(d.allowedIps,undefined);
 }
});
test('unknown fields and oversized/private replies fail closed',()=>{
 for(const [key,value]of[['uri','private-token'],['uuid','private-token'],['password','private-token'],['address','private-token'],['name','x'.repeat(81)],['server','x'.repeat(260)],['protocol','private-token'],['sni','x'.repeat(254)]]){const d=details();d[key]=value;assert.equal(parser.parseProfileDetails(frame(d),7),null)}
 assert.equal(parser.parseProfileDetails(frame(),8),null);assert.equal(parser.parseProfileDetails('private-token',7),null);assert.equal(parser.parseProfileDetails('x'.repeat(16385),7),null);
});
function context(){const c=vm.createContext({NativeSnapshot:parser,nativeCanAct:true,nativeDetailsProfileId:'one',nativeSnapshot:{instanceId:'instance',revision:7,profiles:[{id:'one'},{id:'two'}]},nativeProfileDetails:null,nativeProfileDetailsStatus:'',_nativeDetailsRead:null,_nativeDetailsGeneration:0,_nativeDetailsContext:null,backendPath:'/synthetic/backend.sh',nativeProfileDetailsComponent:{createObject:(_,p)=>({...p,destroy(){this.destroyed=true}})}});c.root=c;c.profileActions=c;for(const name of ['clearNativeProfileDetails','nativeProfileDetailsCurrent','refreshNativeProfileDetails','finishNativeProfileDetails']){const start=source.indexOf('  function '+name+'('),end=source.indexOf('\n  }',start)+4;vm.runInContext(source.slice(start,end),c)}return c;}
test('exact selected record request and disposable result',()=>{const c=context();assert(c.refreshNativeProfileDetails());const p=c._nativeDetailsRead;assert.equal(p.command.join('|'),'bash|/synthetic/backend.sh|native-profile-details|one');c.finishNativeProfileDetails(p,0,frame());assert.equal(c.nativeProfileDetails.server,'server.invalid:443');assert(p.destroyed)});
test('stale selection revision instance admission and deleted record never display reply',()=>{
 for(const change of [c=>c.nativeDetailsProfileId='',c=>c.nativeDetailsProfileId='two',c=>c.nativeSnapshot.revision++,c=>c.nativeSnapshot.instanceId='new',c=>c.nativeCanAct=false,c=>c.nativeSnapshot.profiles=[]]){const c=context();c.refreshNativeProfileDetails();const p=c._nativeDetailsRead;change(c);c.finishNativeProfileDetails(p,0,frame());assert.equal(c.nativeProfileDetails,null);assert(p.destroyed)}
});
test('clear erases metadata, failures never echo raw input',()=>{const c=context();c.refreshNativeProfileDetails();c.finishNativeProfileDetails(c._nativeDetailsRead,1,'private-token');assert.equal(c.nativeProfileDetailsStatus,'failed');c.clearNativeProfileDetails();assert.equal(c.nativeProfileDetails,null);assert.equal(c._nativeDetailsContext,null);assert.equal(c.nativeProfileDetailsStatus,'')});
const panel = fs.readFileSync(__dirname + '/../plugin/Panel.qml', 'utf8');
test('changing selection closes details and clears QR refusal', () => {
    const handler = /\bonNativeSelectedProfileChanged:\s*\{([^{}]*)\}/.exec(panel);
    assert.ok(handler, 'expected Panel.qml selection handler');
    const state = {nativeExpandedDetailsId: 'previous-profile', nativeQrRefusalCode: 'previous-refusal'};

    vm.runInNewContext(handler[1], state, {timeout: 100});

    assert.equal(state.nativeExpandedDetailsId, '', 'expanded details');
    assert.equal(state.nativeQrRefusalCode, '', 'QR refusal');
});
test('UI explicit expansion reuses old grid and clears on page change', () => {
    const start=panel.indexOf('  onPageChanged: {');
    assert(start>=0);
    const state={nativeExpandedDetailsId:'previous-profile',nativeQrRefusalCode:'previous-refusal',
        startupPrompt:null,nativeProtocolChoices:null,subscriptionUsagePrompt:null};
    vm.runInNewContext(panel.slice(start+'  onPageChanged: {'.length,panel.indexOf('\n  }',start)),state);
    assert.equal(state.nativeExpandedDetailsId,'');
    assert.equal(state.nativeQrRefusalCode,'');
    assert(panel.includes('onClicked: root.toggleNativeProfileDetails()'));
    assert(panel.includes('DetailPair { label: root.textFor("metric.server"); value: vless.nativeProfileDetails'));
    const component = source.slice(source.indexOf('id: nativeProfileDetailsComponent'),
                                   source.length);
    assert(component.includes('property Timer watchdog: Timer'));
    assert(!component.includes('console.'));
});
console.log(`${count} native profile-details tests passed`);
