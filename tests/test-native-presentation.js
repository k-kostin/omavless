// SPDX-License-Identifier: MIT
const assert=require('node:assert/strict'),fs=require('node:fs'),vm=require('node:vm'),path=require('node:path');
const p=vm.createContext({});vm.runInContext(fs.readFileSync(path.join(__dirname,'../plugin/NativePresentation.js'),'utf8'),p);
function fixture(){
  const snapshot={instanceId:'test',revision:1,lastKnownActual:'connected',lastProfileId:'one',
    desired:{connected:true,profileId:'one',mode:'global',generation:1},
    profiles:[{id:'one',name:'Synthetic <b>name</b>',favorite:false}],subscriptions:[]};
  const observation={instanceId:'test',revision:1,lastKnownActual:'connected',availability:'observed',
    desired:{connected:true,mode:'global',generation:1},facts:{ownedCoreRunning:true,desiredProfileMatchesOwned:true,
      ownedControllerConfigVerified:true,visibleMihomoCount:1,visibleTunCount:1}};
  return {snapshot,observation};
}
let n=0;function test(name,f){try{f();n++;}catch(e){e.message=name+': '+e.message;throw e;}}
test('group rows preserve display order and safely handle arbitrary subscription IDs',()=>{
  const subs=['empty','__proto__','constructor'].map(id=>({id}));
  const profiles=[
    {id:'a',subscriptionId:'constructor',missing:true},
    {id:'b',subscriptionId:'__proto__',compatibilityIssue:'unsupported_field'},
    {id:'c',subscriptionId:''},
    {id:'d',subscriptionId:'constructor'}
  ];
  const expanded=Object.create(null);
  expanded.constructor=true;
  const order=rows=>Array.from(rows,r=>r.kind==='profile'?r.profile.id:
    [r.subscription.id,r.count,r.expanded]);
  assert.deepEqual(order(p.groupRows(profiles,subs,expanded,false)),
    ['c',['empty',0,false],['__proto__',1,false],['constructor',2,true],'a','d']);
  assert.deepEqual(order(p.groupRows(profiles,subs,expanded,true)),
    ['c',['__proto__',1,true],'b',['constructor',2,true],'a','d']);
  assert.equal(expanded.__proto__,undefined);
});
function listModel(rows) {
  const values=rows.map(row=>({rowKey:row.key,rowJson:JSON.stringify(row)}));
  const counts={get:0,remove:0,insert:0,move:0,update:0};
  return {
    values, counts,
    get count(){return values.length;},
    get(index){counts.get++;return values[index];},
    remove(index){counts.remove++;values.splice(index,1);},
    insert(index,row){counts.insert++;values.splice(index,0,row);},
    move(from,to,size){
      assert.equal(size,1);
      assert(from>to);
      counts.move++;
      values.splice(to,0,values.splice(from,1)[0]);
    },
    setProperty(index,name,value){counts.update++;values[index][name]=value;}
  };
}
const rowKey=row=>row.key;
function assertRows(model, rows) {
  assert.deepEqual(model.values.map(row=>row.rowKey),rows.map(rowKey));
  assert.deepEqual(model.values.map(row=>JSON.parse(row.rowJson)),rows);
}
test('reconciliation preserves surviving row objects through move, update, insertion and removal',()=>{
  const existing=['__proto__','removed','middle','constructor','toString'].map((key,i)=>({key,i}));
  const model=listModel(existing);
  const oldRows=new Map(model.values.map(row=>[row.rowKey,row]));
  const wanted=[{...existing[4],i:47},{key:'new',i:5},existing[0],existing[3]];
  p.reconcileRows(model,wanted,rowKey);
  assertRows(model,wanted);
  for(const key of ['__proto__','constructor','toString'])
    assert.equal(model.values.find(row=>row.rowKey===key),oldRows.get(key));
  assert.deepEqual(model.counts,{get:5,remove:2,insert:1,move:1,update:1});
  p.reconcileRows(model,[],rowKey);
  assertRows(model,[]);
  p.reconcileRows(model,wanted,rowKey);
  assertRows(model,wanted);
});
test('reversing all 256 rows reads every old row once and preserves every object',()=>{
  const old=Array.from({length:256},(_,i)=>({key:'profile:'+i,i}));
  const model=listModel(old);
  const delegates=model.values.slice().reverse();
  const wanted=old.slice().reverse();
  p.reconcileRows(model,wanted,rowKey);
  assertRows(model,wanted);
  assert(model.values.every((row,index)=>row===delegates[index]));
  assert.deepEqual(model.counts,{get:256,remove:0,insert:0,move:255,update:0});
  p.reconcileRows(model,wanted,rowKey);
  assert.deepEqual(model.counts,{get:512,remove:0,insert:0,move:255,update:0});
});
test('reconciliation handles permutations and mixed membership without reading new rows',()=>{
  const old=Array.from({length:256},(_,i)=>({key:'row:'+i,i}));
  let state=42;
  function next() {state=(1664525*state+1013904223)>>>0;return state;}
  for(let trial=0;trial<80;trial++) {
    const wanted=old.filter(()=>next()%7>0).map(row=>({...row}));
    wanted.push({key:'new:'+trial,i:trial});
    for(let i=wanted.length-1;i>0;i--) {
      const j=next()%(i+1);
      [wanted[i],wanted[j]]=[wanted[j],wanted[i]];
    }
    wanted[0].i=-1;
    const model=listModel(old);
    const identity=new Map(model.values.map(row=>[row.rowKey,row]));
    p.reconcileRows(model,wanted,rowKey);
    assertRows(model,wanted);
    assert.equal(model.counts.get,256);
    for(const entry of model.values)
      if(identity.has(entry.rowKey)) assert.equal(entry,identity.get(entry.rowKey));
  }
});
test('shared panel and TUI connection health facts',()=>{
 const cases=JSON.parse(fs.readFileSync(path.join(__dirname,'fixtures/native_connection_health.json'),'utf8'));
 for(const row of cases){
  const {snapshot:s,observation:o}=fixture();
  s.desired.connected=o.desired.connected=row.connected;
  s.lastKnownActual=o.lastKnownActual=row.connected?'connected':'disconnected';
  Object.assign(o.facts,{ownedCoreRunning:row.connected,ownedControllerConfigVerified:row.connected,
    desiredProfileMatchesOwned:row.connected,visibleMihomoCount:row.visible,ownedAuxiliaryMihomoCount:row.auxiliary,
    visibleTunCount:row.managedTun,managedTunCount:row.managedTun});
  const state=p.project(s,o,false).state;
  assert.equal(state==='unavailable'?'unverified':state,row.expected,row.name);
 }
});
test('connected is observed ownership, not desired intent alone',()=>{
  const {snapshot:s,observation:o}=fixture();const r=p.project(s,o,false);
  assert.equal(r.connected,true);assert.equal(r.activeId,'one');assert.equal(r.state,'connected');
  assert.equal(p.catalog(s).profiles[0].name,'Synthetic <b>name</b>');assert(!('internet' in r));
  assert.equal(p.project(s,null,false).connected,false);assert.equal(p.project(s,o,true).state,'unavailable');
});
test('stale identity/revision/generation and inconsistent modes never imply connected',()=>{
  for(const change of [o=>o.instanceId='other',o=>o.revision++,o=>o.desired.generation++,o=>o.desired.mode='rule',o=>o.desired.connected=false,o=>o.availability='unavailable',o=>o.lastKnownActual='disconnected']) {
    const {snapshot:s,observation:o}=fixture();change(o);assert.equal(p.project(s,o,false).state,'unavailable');
  }
});
test('missing ownership or duplicate core/tun is unknown, not healthy',()=>{
  for(const [key,val] of [['ownedCoreRunning',false],['desiredProfileMatchesOwned',false],['ownedControllerConfigVerified',false],['visibleMihomoCount',2],['visibleTunCount',0]]) {
    const {snapshot:s,observation:o}=fixture();o.facts[key]=val;const r=p.project(s,o,false);assert.equal(r.connected,false);assert.equal(r.activeId,'');
  }
});
test('disconnected requires absent runtime resources',()=>{
  const {snapshot:s,observation:o}=fixture();s.lastKnownActual=o.lastKnownActual='disconnected';s.desired.connected=o.desired.connected=false;
  Object.assign(o.facts,{ownedCoreRunning:false,visibleMihomoCount:0,visibleTunCount:0});
  assert.equal(p.project(s,o,false).state,'disconnected');o.facts.visibleTunCount=1;assert.equal(p.project(s,o,false).state,'unavailable');
});
test('only an attributed no-TUN auxiliary core is excluded from tunnel health',()=>{
  const {snapshot:s,observation:o}=fixture();
  o.facts.visibleMihomoCount=2; o.facts.ownedAuxiliaryMihomoCount=1;
  assert.equal(p.project(s,o,false).connected,true);
  assert.equal(o.facts.visibleMihomoCount,2);
  o.facts.visibleMihomoCount=3; assert.equal(p.project(s,o,false).state,'unavailable');
  s.lastKnownActual=o.lastKnownActual='disconnected'; s.desired.connected=o.desired.connected=false;
  Object.assign(o.facts,{ownedCoreRunning:false,visibleMihomoCount:1,visibleTunCount:0});
  assert.equal(p.project(s,o,false).state,'disconnected');
  o.facts.ownedAuxiliaryMihomoCount=2; assert.equal(p.project(s,o,false).state,'unavailable');
});
test('search is bounded, preserves names and does not mutate source order',()=>{
  const list=[{name:'First',favorite:false},{name:'Тест',favorite:true},{name:'<b>First</b>',favorite:false}];
  assert.equal(p.filtered(list,'тЕСТ').length,1);assert.equal(p.filtered(list,'').at(0).name,'Тест');assert.equal(list[0].name,'First');
  assert.equal(p.filtered(Array(300).fill(list[0]),'').length,256);assert.equal(p.filtered(list,'<b>')[0].name,'<b>First</b>');
});
test('catalog retains identity for equal data across VPN changes and detects same-revision edits',()=>{
  const {snapshot,observation}=fixture();
  snapshot.profiles=[{...snapshot.profiles[0],subscriptionId:'sub',missing:false},
    {id:'two',name:'Other',subscriptionId:'sub',missing:false,favorite:true}];
  snapshot.subscriptions=[{id:'sub',name:'Synthetic',profileCount:2,staleCount:0,updatedAt:10}];
  const initial=p.catalog(snapshot);
  const updated=structuredClone(snapshot);
  updated.revision++;
  updated.instanceId='other';
  updated.lastProfileId='two';
  updated.desired={connected:false,profileId:'',mode:'direct',generation:2};
  for (const [failed,pending,unknown] of [[false,null,false],[true,{action:'mode'},true]]) {
    const view=p.project(updated,observation,failed,pending,unknown);
    assert.equal(view.state,'unavailable');
    assert.equal('profiles' in view,false);
    assert.equal(p.catalog(updated,initial),initial);
  }
  for(const change of [
    s=>s.profiles[0].name='Renamed',
    s=>s.profiles[0].favorite=true,
    s=>s.profiles[0].missing=true,
    s=>s.profiles[0].compatibilityIssue='unsupported_option',
    s=>s.profiles.reverse(),
    s=>s.profiles.pop(),
    s=>s.subscriptions[0].staleCount=1,
    s=>s.subscriptions[0].updatedAt=11,
    s=>s.subscriptions[0].name='Renamed subscription'
  ]) {
    const changed=structuredClone(snapshot);change(changed);
    assert.notEqual(p.catalog(changed,initial),initial);
  }
  const empty=p.catalog(null,initial);
  assert.equal(empty.profiles.length,0);assert.equal(empty.subscriptions.length,0);
  assert.equal(p.catalog(null,empty),empty);
  assert.notEqual(p.catalog(snapshot,empty),empty);
});
test('failure and transition states stay distinct from connected',()=>{
  for(const state of ['starting','reconnecting','stopping','failed','manualRecoveryRequired']) {
    const {snapshot:s,observation:o}=fixture();s.lastKnownActual=o.lastKnownActual=state;
    const result=p.project(s,o,false);assert.equal(result.state,state);assert.equal(result.connected,false);assert.equal(result.activeId,'');
  }
  const {snapshot:s,observation:o}=fixture();o.facts=null;assert.equal(p.project(s,o,false).state,'unavailable');
  assert.equal(p.project(null,null,false).state,'unavailable');
});
test('active profile is never inferred from selection, name, last-used or unavailable state',()=>{
  const {snapshot:s,observation:o}=fixture();s.profiles.push({id:'two',name:s.profiles[0].name});s.lastProfileId='two';
  let view=p.project(s,o,false);assert.equal(p.activeProfile(view,s.profiles).id,'one');
  view.activeId='removed';assert.equal(p.activeProfile(view,s.profiles),null);
  for(const state of ['disconnected','unavailable','starting','failed']) {
    view={...view,activeId:'one',state};assert.equal(p.activeProfile(view,s.profiles),null);
  }
  assert.equal(p.activeProfile(null),null);
});
test('foreign TUNs do not become our recovery state or connected device',()=>{
  const {snapshot:s,observation:o}=fixture();
  Object.assign(o.facts,{visibleTunCount:2,managedTunCount:1});
  assert.equal(p.project(s,o,false).state,'connected');
  o.facts.managedTunCount=0;assert.equal(p.project(s,o,false).state,'unavailable');
  s.lastKnownActual=o.lastKnownActual='disconnected';s.desired.connected=o.desired.connected=false;
  Object.assign(o.facts,{ownedCoreRunning:false,visibleMihomoCount:0,managedTunCount:0});
  assert.equal(p.project(s,o,false).state,'disconnected');
  for(const invalid of [-1,3,0.5,null,'0']) {
    o.facts.managedTunCount=invalid; assert.equal(p.project(s,o,false).state,'unavailable');
  }
  o.facts.managedTunCount=1;assert.equal(p.project(s,o,false).state,'unavailable');
});
test('desired mode is never confirmed by pending, unknown, stale or recovery state',()=>{
  const {snapshot:s,observation:o}=fixture();
  assert.equal(p.project(s,o,false).modeConfirmed,true);
  for(const pending of [{action:'mode'},{action:'connect'},{action:'disconnect'}]) {
    const result=p.project(s,o,false,pending,false);
    assert.equal(result.modeConfirmed,false);assert.equal(result.mode,'global');
  }
  assert.equal(p.project(s,o,false,null,true).modeConfirmed,false);
  for(const state of ['starting','reconnecting','stopping','failed','manualRecoveryRequired']) {
    s.lastKnownActual=o.lastKnownActual=state;
    assert.equal(p.project(s,o,false).modeConfirmed,false);
  }
  s.lastKnownActual=o.lastKnownActual='connected';o.revision++;
  assert.equal(p.project(s,o,false).modeConfirmed,false);
  assert.equal(p.project(s,null,false).modeConfirmed,false);
});
test('settled rollback confirms the restored mode, not the attempted desired mode',()=>{
  const {snapshot:s,observation:o}=fixture();
  s.desired.mode='direct';s.revision++;
  assert.equal(p.project(s,o,false).modeConfirmed,false);
  s.desired.mode=o.desired.mode='rule';o.revision=s.revision;
  const result=p.project(s,o,false);assert.equal(result.mode,'rule');assert.equal(result.modeConfirmed,true);
  assert.equal(result.dnsVerified,undefined);assert.equal(result.routesVerified,undefined);
  s.lastKnownActual=o.lastKnownActual='disconnected';s.desired.connected=o.desired.connected=false;
  Object.assign(o.facts,{ownedCoreRunning:false,visibleMihomoCount:0,visibleTunCount:0});
  assert.equal(p.project(s,o,false).modeConfirmed,true); // saved disconnected preference only
});
test('production selector binds confirmation as well as desired mode without new actions',()=>{
  const panel=fs.readFileSync(path.join(__dirname,'../plugin/Panel.qml'),'utf8');
  assert(panel.includes('vless.nativeSnapshotFailed, vless.nativePending, vless.nativeOutcomeUnknown)'));
  for(const mode of ['global','rule','direct']) {
    assert(panel.includes('foreground: root.nativeView.modeConfirmed && root.nativeView.mode === "'+mode+'"'));
  }
});
console.log('native presentation: '+n+' passed');
