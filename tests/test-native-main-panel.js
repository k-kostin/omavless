// SPDX-License-Identifier: MIT
// Actual presentation functions, synthetic metadata only.
const assert=require('node:assert/strict'), fs=require('node:fs'),path=require('node:path'),vm=require('node:vm');
const source=fs.readFileSync(path.join(__dirname,'../plugin/Panel.qml'),'utf8');
const presentation=vm.createContext({});
vm.runInContext(fs.readFileSync(path.join(__dirname,'../plugin/NativePresentation.js'),'utf8'),presentation);
const i18n=vm.createContext({});
vm.runInContext(fs.readFileSync(path.join(__dirname,'../plugin/I18n.js'),'utf8'),i18n);
const standalone={id:'local',name:'Local',protocol:'vless',subscriptionId:'',favorite:false,missing:false};
const managed={id:'managed',name:'Match',protocol:'vless',subscriptionId:'sub',favorite:true,missing:false};
function context(){
  const calls=[];
  const c=vm.createContext({NativePresentation:presentation,subscriptionSortModes:{},profileFilter:'',nativeProtocolFilter:'',nativeExpanded:{},nativeSelectedProfile:'local',nativePowerProfileId:'local',nativePendingPowerTarget:null,nativeTransitionKind:'',nativeObservedTransitionStop:false,modalInputActive:false,coreComponentMissing:false,nativeSubscriptionId:'',pendingSubscriptionDelete:null,
    nativeView:{state:'disconnected',connected:false,mode:'rule',lastProfileId:'local'},
    vless:{nativeCatalog:{profiles:[standalone,managed],subscriptions:[{id:'sub',name:'Synthetic'}]},nativeCanAct:true,nativeCanStop:true,nativeOwner:true,refreshNativeDesktopCapabilities:()=>calls.push(['desktop-capabilities']),requestNativeAction:(...args)=>calls.push(args),nativeSnapshot:{instanceId:'instance',revision:4}},page:'main',nativeFlick:{contentY:90},
    nativeCursor:-1,nativeCursorTarget:null,nativeExpandedDetailsId:'',nativeUsageVisit:0,nativeUsageQueued:false,nativeUsageTargetId:'',subscriptionUsagePrompt:{visible:false},nativeSubscriptionUsage:{visible:false,enabled:false},nativeProtocolChoices:{expanded:false,collapse(){this.expanded=false}},nativeProfiles:{itemAt:()=>null},keyCatcher:{forceActiveFocus(){}},Qt:{callLater:f=>f()}});
  c.vless.batch={canStart:true,probeResult:()=>null};
  c.vless.clearNativeSubscriptionUsage=()=>{c.usageCleared=(c.usageCleared||0)+1};
  c.root=c;c.runtimePanelState='';c.calls=calls;c.textFor=(key,values)=>i18n.translate(key,c.locale||'en',values||{});
  const emptyStart=source.indexOf('  function nativeEmptyProfilesText(');
  vm.runInContext(source.slice(emptyStart,source.indexOf('\n  }',emptyStart)+4),c);
  const subscriptionEmptyStart=source.indexOf('  function nativeEmptySubscriptionsText(');
  if(subscriptionEmptyStart>=0)
    vm.runInContext(source.slice(subscriptionEmptyStart,source.indexOf('\n  }',subscriptionEmptyStart)+4),c);
  c.safeTooltip=value=>{c.sanitizedTooltip=value;return value;};
  const tooltipStart=source.indexOf('  function nativeSubscriptionToggleTooltip(');
  vm.runInContext(source.slice(tooltipStart,source.indexOf('\n  }',tooltipStart)+4),c);
  for(const name of ['closeNativeUsage','nativeRecord','nativeActivateProfile','toggleNativeProfileDetails','buildNativeRows','nativeFiltersActive','nativeFilterSummary','nativeAvailableProtocols','reconcileNativeProtocolFilter','collapseNativeProtocolChooser','setNativeProtocolFilter','resetNativeFilters','sortNativeProbeProfiles','sortNativeProbeResults','subscriptionSortMode','toggleNativeSubscription','nativePowerTarget','nativePowerAction','nativeToggleConnection','openSettings','openSubscriptions','browseNativeSubscription','setNativeCursor','reconcileNativeCursor','moveNativeCursor','activateNativeCursor','requestNativeSubscriptionDelete','editSubscription']){
    const start=source.indexOf('  function '+name+'('),end=source.indexOf('\n  }',start)+4;
    assert(start>=0&&end>start);vm.runInContext(source.slice(start,end),c);
  }
  const lines=source.split('\n');
  for(const name of ['nativeCatalogVisible','nativeCatalogAvailable','nativeCatalog','nativeActiveProfileId']) {
    const index=lines.findIndex(line=>line.startsWith('  readonly property ')&&line.includes(' '+name+': '));
    assert(index>=0,name);
    const continuation=lines[index+1].trim();
    const expression=lines[index].split(' '+name+': ')[1]+(continuation.startsWith('&&')?' '+continuation:'');
    Object.defineProperty(c,name,{get:()=>vm.runInContext(expression,c)});
  }
  Object.defineProperty(c,'nativeRows',{get:()=>c.buildNativeRows()});
  Object.defineProperty(c,'nativeProtocolOptions',{get:()=>c.nativeAvailableProtocols()});
  Object.defineProperty(c,'nativeActionProfile',{get:()=>c.nativeCatalog.profiles.find(p=>p.id===c.nativeSelectedProfile)||null});
  Object.defineProperty(c,'nativeSubscription',{get:()=>c.nativeCatalog.subscriptions.find(s=>s.id===c.nativeSubscriptionId)||null});
  return c;
}
let count=0;function test(name,f){try{f();count++;}catch(e){e.message=name+': '+e.message;throw e;}}
test('saved incompatible server stays visible without becoming a Connect or global target',()=>{
  const c=context(), blocked={...managed,compatibilityIssue:'unsupported_option'};
  c.nativeCatalog.profiles=[standalone,blocked];
  c.nativeExpanded={sub:true};
  c.nativePowerProfileId=c.nativeSelectedProfile=blocked.id;
  assert(c.nativeRows.some(row=>row.kind==='profile'&&row.profile.id===blocked.id));
  assert.equal(c.nativeActivateProfile(blocked.id),false);
  assert.equal(c.nativeToggleConnection(),false);
  assert.equal(c.calls.length,0);
  const start=source.indexOf('  function nativeSubscriptionCompatibilityText(');
  assert(start>=0);
  vm.runInContext(source.slice(start,source.indexOf('\n  }',start)+4),c);
  for (const locale of ['en','ru']) {
    c.locale=locale;
    assert.equal(c.nativeSubscriptionCompatibilityText('sub'),
      c.textFor('subscription.compatibility.count',{count:1}));
  }
  c.nativeCatalog.profiles=[standalone,{...managed,missing:true}];
  c.nativeView.activeId=managed.id;c.nativeView.connected=true;
  c.vless.nativeCanAct=false;
  c.nativeActivateProfile(managed.id);
  assert.deepEqual(c.calls.pop(),['disconnect','','']);
});
test('hidden profile rows never read subscription identity while a refresh status is pending',()=>{
  // QML still evaluates text while visible is false. Execute the real binding,
  // including the active-refresh state reported in #850, without a display.
  const end=source.indexOf('? root.nativeMetadataText : root.nativeSubscriptionResultText()');
  assert(end>=0);
  const block=source.slice(source.lastIndexOf('PlainText {',end),source.indexOf('textFormat:',end));
  const expression=block.slice(block.indexOf('text:')+5).trim();
  const root={nativeMetadataAction:'subscription-refresh',nativeMetadataTargetId:'sub',
    nativeMetadataText:'Refreshing sub',nativeSubscriptionResultText:()=> 'Saved status'};
  for(const [row,expected] of [
    [{isProfile:true,modelData:{kind:'profile',profile:standalone}},'Saved status'],
    [{isProfile:false,modelData:{kind:'profile',profile:standalone}},'Saved status'],
    [{isProfile:false,modelData:{kind:'subscription',subscription:{id:'sub'}}},'Refreshing sub'],
    [{isProfile:false,modelData:{kind:'subscription',subscription:{id:'other'}}},'Saved status'],
  ]) assert.equal(vm.runInNewContext('('+expression+')',{root,nativeRow:row}),expected);
});
test('protocol and name intersect, groups expand temporarily and Reset restores preferences',()=>{
  for (const expanded of [false,true]) {
    const c=context();c.nativeExpanded={sub:expanded};
    c.nativeCatalog.profiles=[standalone,{...managed,protocol:'amneziawg'},
      {...managed,id:'wg',protocol:'wireguard',name:'Match WG'}];
    assert(c.setNativeProtocolFilter('wireguard'));c.profileFilter='Match';
    assert.deepEqual(Array.from(c.nativeRows,r=>r.kind==='profile'?r.profile.id:r.subscription.id),['sub','wg']);
    assert.equal(c.nativeRows[0].expanded,true);c.toggleNativeSubscription('sub');
    assert.equal(c.nativeExpanded.sub,expanded);
    assert.equal(c.nativeFilterSummary(),c.textFor('profiles.filter_count',{matched:1,total:3}));
    assert.equal(c.nativeSelectedProfile,'local');assert.equal(c.calls.length,0);
    c.resetNativeFilters();assert.equal(c.profileFilter,'');assert.equal(c.nativeProtocolFilter,'');
    assert.equal(c.nativeRows.find(r=>r.kind==='subscription').expanded,expanded);
  }
});
test('filter controls cannot retarget selection/connection or misreport unavailable as empty',()=>{
  const c=context();c.nativeView.connected=true;c.nativeView.activeId='managed';
  c.nativeCatalog.profiles[1]={...managed,protocol:'wireguard'};
  assert(c.setNativeProtocolFilter('wireguard'));c.profileFilter='absent';assert.equal(c.nativeRows.length,0);
  assert.equal(c.nativeSelectedProfile,'local');assert.equal(c.nativeView.activeId,'managed');
  assert.equal(c.nativeEmptyProfilesText(),c.textFor('profiles.no_filter_match'));
  assert.equal(c.nativeFilterSummary(),c.textFor('profiles.filter_count',{matched:0,total:2}));
  c.vless.nativeSnapshotFailed=true;
  assert.equal(c.nativeEmptyProfilesText(),c.textFor('native.profiles.unavailable'));
  assert.equal(c.nativeFilterSummary(),'');c.vless.nativeSnapshotFailed=false;
  c.runtimePanelState='appStopped';assert.equal(c.setNativeProtocolFilter('vless'),false);
  assert.equal(c.nativeFilterSummary(),'');assert.equal(c.calls.length,0);
});
test('subscription scope counts only its profiles, removal stays missing and navigation resets both',()=>{
  const c=context();c.profileFilter='no match';c.setNativeProtocolFilter('tuic');
  assert(c.browseNativeSubscription('sub'));assert.equal(c.profileFilter,'');assert.equal(c.nativeProtocolFilter,'');
  assert.equal(c.nativeFilterSummary(),c.textFor('profiles.filter_count',{matched:1,total:1}));
  assert.equal(c.setNativeProtocolFilter('wireguard'),false);assert.equal(c.nativeRows.length,1);
  c.nativeCatalog.subscriptions=[];assert.equal(c.nativeFilterSummary(),'');
  assert.equal(c.nativeEmptyProfilesText(),c.textFor('native.profiles.subscription_missing'));
  c.openSubscriptions();assert.equal(c.nativeProtocolFilter,'');assert.equal(c.calls.length,0);
});
test('protocol choices reflect unfiltered inventory in the current scope, not search or connection',()=>{
  const c=context();
  assert.deepEqual(Array.from(c.nativeProtocolOptions),['vless']);
  assert.equal(c.setNativeProtocolFilter('vless'),false);
  c.nativeCatalog.profiles.push({...managed,id:'wg',protocol:'wireguard'});
  c.profileFilter='absent';
  c.nativeView.connected=true;c.nativeView.activeId='local';
  assert.deepEqual(Array.from(c.nativeProtocolOptions),['vless','wireguard']);
  assert.equal(c.setNativeProtocolFilter('trojan'),false);
  assert(c.setNativeProtocolFilter('wireguard'));assert.equal(c.nativeRows.length,0);
  assert.deepEqual(Array.from(c.nativeProtocolOptions),['vless','wireguard']);
  assert(c.browseNativeSubscription('sub'));
  assert.deepEqual(Array.from(c.nativeProtocolOptions),['vless','wireguard']);
  c.nativeCatalog.profiles=c.nativeCatalog.profiles.filter(p=>p.id!=='wg');
  c.nativeProtocolFilter='wireguard';c.profileFilter='keep this search';
  c.reconcileNativeProtocolFilter();
  assert.equal(c.nativeProtocolFilter,'');assert.equal(c.profileFilter,'keep this search');
  assert.deepEqual(Array.from(c.nativeProtocolOptions),['vless']);
  c.nativeCatalog.subscriptions=[];
  assert.deepEqual(Array.from(c.nativeProtocolOptions),[]);
  c.page='main';c.vless.nativeSnapshotFailed=true;
  assert.deepEqual(Array.from(c.nativeProtocolOptions),[]);
  assert.equal(c.setNativeProtocolFilter('vless'),false);
  c.vless.nativeSnapshotFailed=false;c.runtimePanelState='appStopped';
  assert.deepEqual(Array.from(c.nativeProtocolOptions),[]);
  assert.equal(c.calls.length,0);
});
test('protocols present only outside the browsed subscription are not offered',()=>{
  const c=context();c.nativeCatalog.profiles[0]={...standalone,protocol:'amneziawg'};
  assert.deepEqual(Array.from(c.nativeProtocolOptions),['vless','amneziawg']);
  assert(c.browseNativeSubscription('sub'));
  assert.deepEqual(Array.from(c.nativeProtocolOptions),['vless']);
  assert.equal(c.setNativeProtocolFilter('amneziawg'),false);
  assert.equal(c.setNativeProtocolFilter('vless'),false);
});
test('Details reveals the same selected target through both filters without changing connection',()=>{
  const c=context();c.nativeView.connected=true;c.nativeView.activeId='managed';
  c.nativeCatalog.profiles[1]={...managed,protocol:'wireguard'};
  c.profileFilter='Other';assert(c.setNativeProtocolFilter('wireguard'));
  c.scrollPanelControlIntoView=()=>{};
  assert(c.toggleNativeProfileDetails());assert.equal(c.nativeExpandedDetailsId,'local');
  assert.equal(c.profileFilter,'');assert.equal(c.nativeProtocolFilter,'');
  assert.equal(c.nativeSelectedProfile,'local');assert.equal(c.nativeView.activeId,'managed');
  assert.equal(c.calls.length,0);
});
test('already-open Details hidden by filters reveals instead of closing; visible second click collapses',()=>{
  for(const filter of ['name','protocol','both']) for(const selected of ['local','managed']) {
    const c=context();c.nativeSelectedProfile=selected;c.nativeExpandedDetailsId=selected;
    c.nativeView.connected=true;c.nativeView.activeId=selected==='local'?'managed':'local';
    c.nativeCatalog.profiles[1]={...managed,protocol:'wireguard'};
    c.nativeExpanded.sub=false;c.scrollPanelControlIntoView=()=>{};
    if(filter!=='protocol')c.profileFilter='absent';
    if(filter!=='name')assert(c.setNativeProtocolFilter(selected==='local'?'wireguard':'vless'));
    assert(c.toggleNativeProfileDetails());assert.equal(c.nativeExpandedDetailsId,selected);
    assert.equal(c.profileFilter,'');assert.equal(c.nativeProtocolFilter,'');
    assert(c.nativeRows.some(r=>r.kind==='profile'&&r.profile.id===selected));
    assert.equal(c.nativeSelectedProfile,selected);assert.notEqual(c.nativeView.activeId,selected);
    assert(c.toggleNativeProfileDetails());assert.equal(c.nativeExpandedDetailsId,'');
    assert.equal(c.calls.length,0);
  }
});
test('Details navigates out of a different subscription to its exact preserved target',()=>{
  for(const selected of ['local','managed']) for(const expanded of [false,true])
    for(const filter of ['none','name','protocol','both']) {
      const c=context();c.nativeSelectedProfile=selected;
      // Model the real synchronous onPageChanged clear before the handler
      // restores the exact Details ID on the newly visible Main page.
      let page=c.page;
      Object.defineProperty(c,'page',{get:()=>page,set:value=>{
        if(page!==value)c.nativeExpandedDetailsId='';page=value;
      }});
      c.nativeCatalog.subscriptions.push({id:'other',name:'Other subscription'});
      c.nativeCatalog.profiles.push({...managed,id:'other-profile',subscriptionId:'other'});
      c.nativeCatalog.profiles.push({...managed,id:'other-protocol',protocol:'trojan',subscriptionId:'other'});
      c.nativeView.connected=true;c.nativeView.activeId='other-profile';
      c.nativeExpanded={sub:false,other:true};
      assert(c.browseNativeSubscription('other'));
      c.nativeExpandedDetailsId=expanded?selected:'';
      if(filter==='name'||filter==='both')c.profileFilter='absent';
      if(filter==='protocol'||filter==='both')assert(c.setNativeProtocolFilter('trojan'));
      c.scrollPanelControlIntoView=()=>{};
      assert(c.toggleNativeProfileDetails());
      assert.equal(c.page,'main');assert.equal(c.nativeSubscriptionId,'');
      assert.equal(c.nativeExpandedDetailsId,selected);
      assert(c.nativeRows.some(r=>r.kind==='profile'&&r.profile.id===selected));
      assert.equal(c.nativeSelectedProfile,selected);assert.equal(c.nativeView.activeId,'other-profile');
      assert.equal(c.profileFilter,'');assert.equal(c.nativeProtocolFilter,'');
      assert.equal(c.nativeExpanded.other,true);
      assert(c.toggleNativeProfileDetails());assert.equal(c.nativeExpandedDetailsId,'');
      assert.equal(c.calls.length,0);
    }
});
test('Details in its own subscription preserves that browsing scope',()=>{
  const c=context();c.nativeSelectedProfile='managed';
  assert(c.browseNativeSubscription('sub'));c.profileFilter='absent';
  assert(c.toggleNativeProfileDetails());assert.equal(c.page,'subscription');
  assert.equal(c.nativeSubscriptionId,'sub');assert.equal(c.nativeExpandedDetailsId,'managed');
  assert(c.nativeRows.some(r=>r.kind==='profile'&&r.profile.id==='managed'));
  assert.equal(c.calls.length,0);
});
test('protocol filters join Main and subscription Tab order before name search',()=>{
  const from=source.indexOf('  function panelTabTargets()'),to=source.indexOf('\n  function availablePanelTabTargets()',from);
  const code=source.slice(from,to),names=Array.from(new Set(code.match(/\bnative[A-Z]\w*/g)));
  for(const page of ['main','subscription']) {
    const c=vm.createContext({page,vless:{nativeOwner:true},showMainConnectionTest:false,showMainLatencySection:false});
    c.root=c;c.bootstrapRequired=false;
    for(const name of names)c[name]={focusTarget:name,count:0};
    const chips=['all','vless','trojan','hysteria2','tuic','wireguard','amneziawg','reset'];
    for(const name of ['rowPin','rowRename','rowEdit','rowQr','rowExport','rowDetails','rowDelete']) c[name]=name;
    c.nativeRequiredComponents={focusTargets:[]};
    c.nativeProtocolChoices={tabTargets:()=>chips};
    vm.runInContext(code,c);const targets=Array.from(c.panelTabTargets());
    const search=targets.indexOf(c.nativeSearch);
    assert.deepEqual(targets.slice(search-chips.length,search),chips);
    assert.equal(targets.filter(x=>x==='wireguard').length,1);
  }
});
test('visible checks have one Tab stop in screen order and hidden checks have none',()=>{
  const from=source.indexOf('  function panelTabTargets()'),to=source.indexOf('\n  function availablePanelTabTargets()',from);
  const code=source.slice(from,to),names=Array.from(new Set(code.match(/\bnative[A-Z]\w*/g)));
  for(const page of ['main','subscription']) for(const testVisible of [false,true]) for(const pingVisible of [false,true]) {
    const c=vm.createContext({page,vless:{nativeOwner:true},showMainConnectionTest:testVisible,showMainLatencySection:pingVisible});
    c.root=c;c.bootstrapRequired=false;
    for(const name of names)c[name]={focusTarget:name,count:0};
    for(const name of ['rowPin','rowRename','rowEdit','rowQr','rowExport','rowDetails','rowDelete'])c[name]=name;
    c.nativeRequiredComponents={focusTargets:[]};c.nativeProtocolChoices={tabTargets:()=>[]};
    vm.runInContext(code,c);const targets=Array.from(c.panelTabTargets());
    const expected=[c.nativeDirect,c.nativeConnectionChecks];
    for(const [visible,target] of [[testVisible,c.nativeTestButton],[pingVisible,c.nativePingTest]]) {
      assert.equal(targets.filter(x=>x===target).length,page==='main'&&visible?1:0);
      if(visible)expected.push(target);
    }
    expected.push(c.nativeSubscriptionsButton);
    if(page==='main')for(let n=1;n<expected.length;n++)assert(targets.indexOf(expected[n-1])<targets.indexOf(expected[n]));
  }
});
test('empty native list guidance distinguishes unavailable, absent, filtered and managed data',()=>{
  for(const locale of ['en','ru']) {
    const c=context();c.locale=locale;
    assert.equal(c.nativeEmptyProfilesText(),c.textFor('native.profiles.empty'));
    c.profileFilter='Synthetic <b>имя</b>';
    assert.equal(c.nativeEmptyProfilesText(),c.textFor('profiles.no_match',{query:c.profileFilter}));
    c.vless.nativeSnapshotFailed=true;
    assert.equal(c.nativeEmptyProfilesText(),c.textFor('native.profiles.unavailable'));
    c.vless.nativeSnapshotFailed=false;c.vless.nativeSnapshot=null;
    assert.equal(c.nativeEmptyProfilesText(),c.textFor('native.profiles.unavailable'));
    c.vless.nativeSnapshot={};c.page='subscription';c.nativeSubscriptionId='removed';
    assert.equal(c.nativeEmptyProfilesText(),c.textFor('native.profiles.subscription_missing'));
    c.nativeSubscriptionId='sub';
    assert.equal(c.nativeEmptyProfilesText(),c.textFor('profiles.no_match',{query:c.profileFilter}));
    c.profileFilter='';
    assert.equal(c.nativeEmptyProfilesText(),c.textFor('native.profiles.subscription_empty'));
    assert.equal(c.calls.length,0);
  }
  assert.match(source,/PlainText \{[^\n]*text: root.nativeEmptyProfilesText\(\)/);
});
test('Subscriptions label distinguishes loading, failed reads and confirmed empty metadata without actions',()=>{
  const line=source.split('\n').find(s=>s.includes('visible: root.page === "subscriptions" && root.nativeCatalog.subscriptions.length === 0; text:'));
  assert(line,'actual Subscriptions empty-label sink');
  const visible=line.match(/visible: (.*?); text:/)[1];
  const text=line.match(/; text: (.*?); color:/)[1];
  for(const locale of ['en','ru']) {
    const c=context();c.locale=locale;c.page='subscriptions';c.nativeCatalog.subscriptions=[];
    const rendered=()=>vm.runInContext(visible,c)?vm.runInContext(text,c):'';
    c.vless.nativeSnapshot=null;c.vless.nativeSnapshotFailed=false;
    assert.equal(rendered(),c.textFor('native.subscriptions.loading'));
    c.vless.nativeSnapshotFailed=true;
    assert.equal(rendered(),c.textFor('native.subscriptions.unavailable'));
    // Service publishes a new snapshot before clearing the failed-read flag.
    c.vless.nativeSnapshot={instanceId:'instance',revision:4};
    assert.equal(rendered(),c.textFor('native.subscriptions.unavailable'));
    c.vless.nativeSnapshotFailed=false;
    assert.equal(rendered(),c.textFor('native.subscriptions.empty'));
    c.vless.nativeSnapshotFailed=true;
    assert.equal(rendered(),c.textFor('native.subscriptions.unavailable'));
    c.nativeCatalog.subscriptions=[{id:'sub',name:'Synthetic'}];
    assert.equal(rendered(),''); // Retain cached rows and the separate error banner.
    c.vless.nativeSnapshotFailed=false;
    assert.equal(rendered(),'');
    c.page='main';c.nativeCatalog.subscriptions=[];
    assert.equal(rendered(),'');
    c.page='settings';
    assert.equal(rendered(),'');
    assert.equal(c.calls.length,0);
  }
  assert.match(source,/id: nativeRefresh;[^\n]*onClicked: vless.refresh\(\)/);
  assert(source.includes('visible: vless.nativeSnapshotFailed && !setupPage.needsAttention && root.runtimePanelState === "" && !vless.nativeRuntimeRefreshing; text: root.textFor("native.refreshFailed")'));
});
test('Subscriptions actions form one compact group and preserve actual targets and gates',()=>{
  const start=source.indexOf('id: nativeSubscriptionActions\n');
  assert(start>=0,'one named adaptive action group, not two arbitrary stacked buttons');
  const group=source.slice(start,source.indexOf('id: nativeBatchCheck;',start));
  assert(group.includes('id: nativeSubscriptionAdd;') && group.includes('id: nativeSubscriptionRefreshAll;'));
  assert.match(source.slice(start-25,start),/Flow \{/);
  function expression(id,prop) {
    const line=source.split('\n').find(s=>s.includes('id: '+id+';'));
    assert(line,id);
    const match=line.match(new RegExp('(?:; |\\{ )'+prop+': ([^;]+)'));
    assert(match,id+' '+prop);return match[1];
  }
  const c=context();c.page='subscriptions';c.nativeCatalog.subscriptions=[];
  const add=expression('nativeSubscriptionAdd','enabled');
  const updateVisible=expression('nativeSubscriptionRefreshAll','visible');
  const updateEnabled=expression('nativeSubscriptionRefreshAll','enabled');
  for(const allowed of [false,true]) {
    c.vless.nativeCanAct=allowed;c.vless.nativeSubscriptionLoading=false;c.vless.nativeSubscriptionDraft=null;c.vless.batch.canStart=allowed;
    assert.equal(vm.runInContext(add,c),allowed);
    assert.equal(vm.runInContext(updateVisible,c),false);
    assert.equal(vm.runInContext(updateEnabled,c),false);
    c.nativeCatalog.subscriptions=[{id:'sub',name:'Synthetic'}];
    assert.equal(vm.runInContext(updateVisible,c),true);
    assert.equal(vm.runInContext(updateEnabled,c),allowed);
    c.vless.batch.canStart=false;assert.equal(vm.runInContext(updateEnabled,c),false);
    c.vless.nativeSubscriptionDraft={};assert.equal(vm.runInContext(add,c),false);
    c.vless.nativeSubscriptionDraft=null;c.vless.nativeSubscriptionLoading=true;
    assert.equal(vm.runInContext(add,c),false);
    c.nativeCatalog.subscriptions=[];
  }
  c.page='main';c.nativeCatalog.subscriptions=[{id:'sub'}];
  assert.equal(vm.runInContext(updateVisible,c),false);
  assert.equal(c.calls.length,0);
  assert.match(group,/onClicked: root.addSubscription\(\)/);
  assert.match(group,/onClicked: vless.batch.start\("subscriptions"\)/);
  assert.match(source,/onAction: root.browseNativeSubscription\(nativeSubscriptionRow.modelData.id\)/);
});
test('recovery Disconnect follows independent stop admission even when profile metadata failed',()=>{
  const control=source.match(/id: nativeRecoveryDisconnect\n([\s\S]*?)\n          \}/)[1];
  const visible=control.match(/visible: (.*)/)[1];
  const enabled=control.match(/\n\s+enabled: ([\s\S]*?)\n\s*onClicked:/)[1];
  const recovery=control.match(/readonly property bool recoveryStop: ([\s\S]*?)\n\s*text:/)[1];
  const observed=source.match(/readonly property bool nativeObservedTransitionStop: ([\s\S]*?)\n  \//)[1];
  const c=context();c.nativeTransitionKind='';c.vless.nativeMetadataBusy=false;
  Object.defineProperties(c,{
    nativeObservedTransitionStop:{get:()=>vm.runInContext(observed,c)},
    recoveryStop:{get:()=>vm.runInContext(recovery,c)},
    enabled:{get:()=>vm.runInContext(enabled,c)},
  });
  c.vless.nativeFactsCurrent=true;
  c.vless.nativeStopAttempt=null;c.vless.nativeCanTargetedStop=false;
  c.nativeView.state='unavailable';c.nativeView.connected=false;
  c.vless.nativeSnapshot=null;c.vless.nativeSnapshotFailed=false;c.vless.nativeCanStop=false;
  assert.equal(vm.runInContext(visible,c),false);
  c.vless.nativeSnapshot={instanceId:'instance',revision:4};c.vless.nativeSnapshotFailed=true;
  assert.equal(vm.runInContext(visible,c),false);
  c.vless.nativeCanStop=true;assert.equal(vm.runInContext(visible,c),true);
  c.vless.nativeSnapshotFailed=false;c.nativeView.state='manualRecoveryRequired';c.vless.nativeCanStop=true;
  assert.equal(vm.runInContext(visible,c),true);assert.equal(vm.runInContext(enabled,c),true);
  for (const transition of ['starting','reconnecting']) {
    c.nativeTransitionKind=transition;c.nativeView.state=transition;
    assert.equal(vm.runInContext(visible,c),true);
    c.vless.nativeCanStop=false;
    assert.equal(vm.runInContext(visible,c),false);
    c.vless.nativeCanStop=true;
  }
  c.nativeTransitionKind='stopping';c.nativeView.state='stopping';
  assert.equal(vm.runInContext(visible,c),false);
  c.vless.nativeCanStop=false;assert.equal(vm.runInContext(enabled,c),false);
  c.nativeTransitionKind='connect';assert.equal(vm.runInContext(visible,c),false);
  c.nativeTransitionKind='';c.nativeView.state='disconnected';assert.equal(vm.runInContext(visible,c),false);
  assert.match(control,/onClicked: if \(enabled\) vless.requestNativeAction\("disconnect", "", ""\)/);
  c.nativeTransitionKind='connect';c.vless.nativeCanTargetedStop=true;
  assert.equal(vm.runInContext(visible,c),true);assert.equal(vm.runInContext(enabled,c),true);
  c.vless.nativeStopAttempt={state:'accepted'};c.vless.nativeCanTargetedStop=false;
  assert.equal(vm.runInContext(visible,c),true);assert.equal(vm.runInContext(enabled,c),false);
  assert.equal(c.calls.length,0);
});
test('Subscriptions Tab order follows header, recovery, action group and row actions without duplicates',()=>{
  const from=source.indexOf('  function panelTabTargets()'),to=source.indexOf('\n  function availablePanelTabTargets()',from);
  const code=source.slice(from,to),names=Array.from(new Set(code.match(/\bnative[A-Z]\w*/g)));
  const c=vm.createContext({page:'subscriptions',vless:{nativeOwner:true},showMainConnectionTest:false,showMainLatencySection:false});
  c.root=c;c.bootstrapRequired=false;
  for(const name of names)c[name]={focusTarget:name,count:0};
  c.nativeSubscriptions={count:2,itemAt:i=>({focusTargets:['subscription-row-'+i]})};
  c.nativeProfiles={count:0};
  vm.runInContext(code,c);
  const targets=Array.from(c.panelTabTargets());
  assert.deepEqual(targets.slice(0,5),[c.nativeSettingsBack,c.nativeRefresh,c.nativeRecoveryDisconnect,c.nativeSubscriptionAdd,c.nativeSubscriptionRefreshAll]);
  assert(targets.indexOf('subscription-row-0')>targets.indexOf(c.nativeSubscriptionRefreshAll));
  assert.equal(targets.filter(t=>t===c.nativeRecoveryDisconnect).length,1);
});
test('subscription toggle describes the actual target and preserves expansion during search',()=>{
  for(const locale of ['en','ru']) {
    const c=context();c.locale=locale;
    c.nativeCatalog.subscriptions[0].name='Synthetic <b>подписка</b>';
    let row=c.nativeRows.find(r=>r.kind==='subscription');
    assert.equal(c.nativeSubscriptionToggleTooltip(row),c.textFor('native.subscriptions.expand',{name:row.subscription.name}));
    assert.equal(c.sanitizedTooltip,c.nativeSubscriptionToggleTooltip(row));
    c.toggleNativeSubscription('sub');row=c.nativeRows.find(r=>r.kind==='subscription');
    assert.equal(c.nativeSubscriptionToggleTooltip(row),c.textFor('native.subscriptions.collapse',{name:row.subscription.name}));
    for(const expanded of [true,false]) {
      c.nativeExpanded={sub:expanded};c.profileFilter='Match';
      row=c.nativeRows.find(r=>r.kind==='subscription');assert.equal(row.expanded,true);
      assert.equal(c.nativeSubscriptionToggleTooltip(row),c.textFor('native.subscriptions.search_expanded'));
      c.toggleNativeSubscription('sub');assert.equal(c.nativeExpanded.sub,expanded);
      c.setNativeCursor(0);c.activateNativeCursor();assert.equal(c.nativeExpanded.sub,expanded);
      c.profileFilter='';assert.equal(c.nativeRows.find(r=>r.kind==='subscription').expanded,expanded);
    }
    assert.equal(c.nativeSubscriptionToggleTooltip({kind:'profile'}),'');
    assert.equal(c.calls.length,0);
  }
});
test('subscription hint wraps within its row and remains available on keyboard focus',()=>{
  const group=source.slice(source.indexOf('id: nativeGroup\n'),source.indexOf('id: nativeGroupRefresh\n'));
  assert.match(group,/text: root.nativeSubscriptionToggleTooltip\(nativeRow.modelData\)/);
  assert.match(group,/visible: nativeGroup.pointerHovered \|\| nativeGroup.activeFocus/);
  assert.match(group,/width: Math.min\(implicitWidth, nativeRow.width\)/);
  assert.match(group,/property: "wrapMode"; value: Text.Wrap/);
  assert.match(group,/x: 0/);
  assert(!group.includes('tooltipText:')); // No second, unbounded shared hint.
});
test('subscription navigation restores list focus after the old Open control disappears',()=>{
  const c=context(),deferred=[];let focused=0;
  c.Qt.callLater=f=>deferred.push(f);
  c.keyCatcher.forceActiveFocus=()=>focused++;
  Object.assign(c.nativeView,{state:'connected',connected:true,activeId:'local'});
  assert.equal(c.browseNativeSubscription('sub'),true);
  assert.equal(focused,0);assert.equal(deferred.length,1);
  deferred.shift()();assert.equal(focused,1);
  c.scrollPanelControlIntoView=()=>{};
  c.moveNativeCursor(1);
  assert.equal(c.nativeSelectedProfile,'managed');
  assert.equal(c.nativeView.activeId,'local');assert.equal(c.calls.length,0);
  assert.equal(c.browseNativeSubscription('missing'),false);assert.equal(deferred.length,0);
  c.browseNativeSubscription('sub');c.page='settings';deferred.shift()();
  assert.equal(focused,1);
  c.browseNativeSubscription('sub');c.nativeSubscriptionId='other';deferred.shift()();
  assert.equal(focused,1);
});
test('missing core blocks row/keyboard connect but never blocks disconnect',()=>{
  const c=context();c.coreComponentMissing=true;
  assert.equal(c.nativeActivateProfile('local'),false);assert.equal(c.nativeToggleConnection(),false);assert.equal(c.calls.length,0);
  c.nativeView.connected=true;c.nativeView.activeId='local';c.nativeView.state='connected';
  c.nativeActivateProfile('local');assert.deepEqual(c.calls.pop(),['disconnect','','']);
  assert.equal(c.nativeActivateProfile('managed'),false);assert.equal(c.calls.length,0);
});
test('selection is not connection; explicit row action alone switches the target',()=>{
  const c=context();Object.assign(c.nativeView,{connected:true,state:'connected',activeId:'managed'});
  c.nativeSelectedProfile='local';assert.equal(presentation.activeProfile(c.nativeView,c.nativeCatalog.profiles).id,'managed');
  const line=source.slice(source.indexOf('id: nativeChoose\n'),source.indexOf('id: rowConnect;'));
  c.nativeRow={profile:standalone,index:0};
  vm.runInContext(line.match(/onClicked: (\{[^\n]*\})/)[1],c);
  assert.equal(c.calls.length,0);assert.equal(c.nativeView.activeId,'managed');
  assert(!line.includes('●'));assert(line.includes('native.profile.selectActions'));
  c.nativeActivateProfile('local');assert.deepEqual(c.calls.pop(),['connect','local','rule']);
  c.nativeActivateProfile('managed');assert.deepEqual(c.calls.pop(),['disconnect','','']);
  assert.match(source,/id: rowConnect;[^\n]*onClicked: root.nativeActivateProfile\(nativeRow.profile.id\)/);
});
test('active identity survives collapsed groups, filtering, and a different selected row',()=>{
  const c=context();Object.assign(c.nativeView,{connected:true,state:'connected',activeId:'managed'});
  c.profileFilter='Local';assert.equal(c.nativeRows.length,1);
  assert.equal(presentation.activeProfile(c.nativeView,c.nativeCatalog.profiles).id,'managed');
  assert.match(source,/id: nativeConnectedIdentity[\s\S]*?textFormat: Text.PlainText/);
  assert(source.includes('root.nativeActiveProfile.subscriptionId === nativeRow.modelData.subscription.id'));
  assert(source.includes('nativeRow.connected ? "action.disconnect" : "action.connect"'));
});
test('one fixed dock uses the explicit selected profile, never the active fallback',()=>{
  const c=context();Object.assign(c.nativeView,{connected:true,state:'connected',activeId:'managed'});
  assert.equal(c.nativeActionProfile.id,'local');
  c.nativeSelectedProfile='removed';assert.equal(c.nativeActionProfile,null);
  assert(!source.includes('nativeHeaderQrRecord'));
  assert(source.includes('onClicked: root.nativeQrRefusalCode = vless.showNativeQr(nativeProfileActions.record)'));
  const dock=source.slice(source.indexOf('id: nativeProfileActions\n'),source.indexOf('AdvancedDiagnostics {'));
  assert(dock.includes('anchors.bottom: nativeAppFooter.visible ? nativeAppFooter.top : parent.bottom'));
  assert(dock.includes('record !== null'));
  assert(dock.includes('native.profile.chooseActions'));
  assert(dock.includes('textFormat: Text.PlainText'));
  assert(dock.includes('Keys.onPressed: function(event) { root.handleNativeNavigationKey(event) }'));
  const rows=source.slice(source.indexOf('id: nativeProfiles\n'),source.indexOf('// nativeProfilesFrame'));
  for(const id of ['rowRename','rowPin','rowDelete','rowQr','rowExport','rowEdit','rowDetails']) {
    assert(!rows.includes('id: '+id+';'));assert.equal(source.split('id: '+id+';').length,2);
  }
  assert(source.includes('anchors.bottom: nativeProfileActions.visible ? nativeProfileActions.top : parent.bottom'));
});
test('dock actions address its named selection, independent of the connected target',()=>{
  for(const id of ['rowPin','rowRename','rowQr','rowExport','rowEdit','rowDelete']) {
    const calls=[],record={uuid:'selected',managed:false};
    const c=vm.createContext({nativeProfileActions:{record},root:{requestRename:r=>calls.push(r),requestFileExport:r=>calls.push(r),handOffToEditor:r=>{calls.push(r);return false},requestDelete:r=>calls.push(r)},vless:{requestNativeProfileAction:(...args)=>calls.push(args),showNativeQr:r=>calls.push(r)}});
    const line=source.split('\n').find(s=>s.includes('id: '+id+';'));
    const code=line.slice(line.indexOf('onClicked: ')+11,line.lastIndexOf(' }'));
    vm.runInContext(code,c);assert.equal(calls.length,1);
    if(id==='rowPin') assert.deepEqual(calls[0],['profile-favorite',record.uuid,true]);
    else assert.equal(calls[0],record);
  }
});
test('connect is always in the name row, not dependent on action selection',()=>{
  const row=source.slice(source.indexOf('id: nativeProfileIdentityRow'),source.indexOf('PlainText { Layout.fillWidth: true; visible: nativeRow.isProfile && vless.batch.probeResult'));
  assert(row.includes('nativeRow.profile.name'));assert(row.includes('id: rowConnect;'));
  assert(!row.includes('visible: nativeRow.selected'));
  assert(row.includes('!nativeRow.profile.missing'));
});
test('details dock reveals selected hidden profile without connecting',()=>{
  const c=context();c.nativeSelectedProfile='managed';c.profileFilter='Local';
  assert(c.toggleNativeProfileDetails());assert.equal(c.profileFilter,'');
  assert.equal(c.nativeExpanded.sub,true);assert.equal(c.nativeExpandedDetailsId,'managed');
  assert.equal(c.calls.length,0);assert(c.toggleNativeProfileDetails());assert.equal(c.nativeExpandedDetailsId,'');
  c.nativeSelectedProfile='deleted';assert.equal(c.toggleNativeProfileDetails(),false);
});
test('power never falls back from a removed or missing connection target',()=>{
  const c=context();c.nativePowerProfileId='removed';assert.equal(c.nativeToggleConnection(),false);
  c.nativePowerProfileId='local';c.nativeCatalog.profiles[0]={...standalone,missing:true};
  assert.equal(c.nativeToggleConnection(),false);assert.equal(c.calls.length,0);
  c.nativeCatalog.profiles[0]=standalone;c.nativeView.state='reconnecting';
  assert.equal(c.nativeActivateProfile('local'),false);assert.equal(c.calls.length,0);
});
test('keyboard scrolling keeps complete settings cards visible and bounds oversized rows',()=>{
  const c=context();c.Style={space:x=>x};
  const start=source.indexOf('  function scrollPanelControlIntoView(');
  vm.runInContext(source.slice(start,source.indexOf('\n  }',start)+4),c);
  const flick=c.nativeFlick;Object.assign(flick,{height:300,contentHeight:1000,contentItem:{},contentY:250});
  const item=(y,height)=>({height,mapToItem:()=>({y})});
  c.nativeQuitSetting={focusTarget:null};c.nativeReleaseCredit={visible:false};
  let target=item(290,30);target.focusScrollItem=item(230,130);
  c.scrollPanelControlIntoView(target);assert.equal(flick.contentY,222);
  flick.contentY=0;target=item(260,30);target.focusScrollItem=item(220,140);
  c.scrollPanelControlIntoView(target);assert.equal(flick.contentY,68);
  flick.contentY=0;target=item(430,30);target.focusScrollItem=item(100,700);
  c.scrollPanelControlIntoView(target);assert.equal(flick.contentY,168);
  flick.contentY=250;c.scrollPanelControlIntoView(item(260,30));assert.equal(flick.contentY,250);
  flick.contentY=100;c.scrollPanelControlIntoView(item(0,30));assert.equal(flick.contentY,0);
  flick.contentY=500;c.scrollPanelControlIntoView(item(990,10));assert.equal(flick.contentY,700);
  flick.contentY=100;target=item(900,30);target.parent={parent:null};
  c.scrollPanelControlIntoView(target);assert.equal(flick.contentY,100);
  const quit=item(880,45);c.nativeQuitSetting.focusTarget=quit;
  c.nativeReleaseCredit=Object.assign(item(940,20),{visible:true});
  flick.contentY=500;c.scrollPanelControlIntoView(quit);assert.equal(flick.contentY,668);
  assert.match(source,/id: actionButton\s+readonly property Item focusScrollItem: settingRow/);
  for (const id of ['nativeSupportCopy','nativeSupportSave'])
    assert(source.includes('id: '+id+'; readonly property Item focusScrollItem: nativeSupportSetting;'));
  for (const [id,section] of [['nativeTestButton','nativeConnectionTestSection'],['nativePingTest','nativeLatencySection']])
    assert(source.includes('id: '+id+'; readonly property Item focusScrollItem: '+section+';'));
});
test('reopening main resets the native scroller without erasing search',()=>{
  const c=context();c.opened=true;c.nativeFlick.contentY=470;c.profileFilter='kept';
  c.nativeQrRefusalCode='error.synthetic_refusal';
  c.vless.refresh=()=>{};
  for(const name of ['importEntryPrompt','subscriptionPrompt','routingPresetPrompt','startupPrompt','onboardingWizard','routingToolsPrompt','helpPrompt','removeReview']) c[name]={dismiss(){}};
  for(const name of ['cancelImport','cancelRename','cancelFileExport','syncNativeOnboarding']) c[name]=()=>{};
  c.keyCatcher={forceActiveFocus(){}};
  const start=source.indexOf('  onOpenedChanged: {');
  const body=source.slice(start+'  onOpenedChanged: {'.length,source.indexOf('\n  }',start));
  vm.runInContext(body,c);
  assert.equal(c.page,'main');assert.equal(c.nativeFlick.contentY,0);assert.equal(c.profileFilter,'kept');
  assert.equal(c.usageCleared,1);assert.equal(c.subscriptionUsagePrompt.visible,false);
  assert.equal(c.nativeQrRefusalCode,'');
  c.opened=false;c.nativeQrRefusalCode='error.synthetic_refusal';c.vless.qrVisible=true;
  c.vless.closeQr=()=>{throw Error('closing panel closed the separate QR window')};
  c.cancelRename=()=>{throw Error('closing panel canceled the separate rename window')};
  c.vless.cancelNativeSubscription=()=>{};
  vm.runInContext(body,c);
  assert.equal(c.nativeQrRefusalCode,'');assert.equal(c.vless.qrVisible,true);
  c.vless.showNativeQr=()=> 'error.synthetic_new_refusal';
  c.nativeSelectedRecord=()=>({uuid:'synthetic-record'});
  const keyHandler=source.match(/onTextKey: (function\(t\) \{[\s\S]*?\n      \})/)[1];
  vm.runInContext(`(${keyHandler})("q")`,c);
  assert.equal(c.nativeQrRefusalCode,'error.synthetic_new_refusal');
});
test('standalone and collapsed subscriptions preserve grouping',()=>{
  const c=context();let rows=c.buildNativeRows();assert.equal(rows.length,2);assert.equal(rows[0].profile.id,'local');assert.equal(rows[1].subscription.id,'sub');
  c.toggleNativeSubscription('sub');rows=c.buildNativeRows();assert.equal(rows.length,3);assert.equal(rows[2].profile.id,'managed');
  c.toggleNativeSubscription('sub');assert.equal(c.buildNativeRows().length,2);
});
test('search expands matching subscription without mutating stored expansion',()=>{
  const c=context();c.profileFilter='MATCH';const rows=c.buildNativeRows();assert.equal(rows.length,2);assert.equal(rows[0].expanded,true);assert.equal(rows[1].profile.id,'managed');assert.equal(c.nativeExpanded.sub,undefined);
  c.profileFilter='absent';assert.equal(c.buildNativeRows().length,0);
});
test('catalog rows read active VPN identity only for explicit subscription ping sorting',()=>{
  const c=context(), view=c.nativeView;
  let statusReads=0;
  Object.defineProperty(c,'nativeView',{get:()=>{statusReads++;return view}});
  c.nativeCatalog.profiles.push({...managed,id:'fast',name:'Fast'});
  c.vless.batch.probeResult=id=>({reachable:true,latencyMs:id==='fast'?10:20});
  const ids=()=>Array.from(c.nativeRows,row=>row.kind==='profile'?row.profile.id:row.subscription.id);
  assert.deepEqual(ids(),['local','sub']);
  assert(c.browseNativeSubscription('sub'));
  statusReads=0;
  assert.deepEqual(ids(),['managed','fast']);
  assert.equal(statusReads,0);
  c.subscriptionSortModes={sub:'pingAsc'};
  assert.deepEqual(ids(),['fast','managed']);
  view.activeId='managed';
  assert.deepEqual(ids(),['managed','fast']);
  assert.equal(statusReads,2);
  const catalog=c.nativeCatalog;
  c.vless.nativeSnapshotFailed=true;
  assert.equal(c.nativeCatalog,catalog);
  assert.equal(c.nativeCatalogAvailable,false);
  c.runtimePanelState='appStopped';
  assert.deepEqual(ids(),[]);
  assert.equal(c.nativeCatalog.subscriptions.length,0);
  c.runtimePanelState='appStarting';
  assert.deepEqual(ids(),[]);
  c.runtimePanelState='';
  assert.equal(c.nativeCatalog,catalog);
});
test('power toggles only verified connected or disconnected state',()=>{
  const c=context();c.nativeToggleConnection();assert.deepEqual(c.calls.pop(),['connect','local','rule']);
  c.nativeView.connected=true;c.nativeView.state='connected';c.nativeToggleConnection();assert.deepEqual(c.calls.pop(),['disconnect','','']);
  c.nativeView.connected=false;c.nativeView.state='unavailable';c.nativeToggleConnection();assert.equal(c.calls.length,0);
  c.nativeView.state='disconnected';c.vless.nativeCanAct=false;c.nativeToggleConnection();assert.equal(c.calls.length,0);
});
test('busy header switch stays out of Tab while explicit Stop is available',()=>{
  const control=source.match(/ToggleSwitch \{([^{}]*root.nativePowerControl = this[^{}]*)\}/)[1];
  const binding=name=>control.match(new RegExp('^\\s*'+name+': (.*)$','m'))[1];
  const c=context();
  Object.defineProperties(c,{
    busy:{get:()=>vm.runInContext(binding('busy'),c)},
    enabled:{get:()=>vm.runInContext(binding('enabled'),c)},
  });
  const tab=()=>vm.runInContext(binding('activeFocusOnTab'),c);
  for(const transition of ['starting','reconnecting']) {
    c.nativeTransitionKind=c.nativeView.state=transition;c.nativeObservedTransitionStop=true;
    assert.equal(c.nativePowerAction(),'disconnect');assert.equal(c.busy,true);
    assert.equal(c.enabled,false);assert.equal(tab(),false);
  }
  c.nativeTransitionKind='';c.nativeObservedTransitionStop=false;
  c.nativeView.state='connected';c.nativeView.connected=true;
  assert.equal(c.busy,false);assert.equal(c.enabled,true);assert.equal(tab(),true);
  c.vless.nativeActionRunning=true;
  assert.equal(c.busy,true);assert.equal(c.enabled,false);assert.equal(tab(),false);
  assert.deepEqual(c.calls,[]);
});
test('one-step reconnect follows confirmed row connection and ignores the editor',()=>{
  const c=context();
  c.nativeSelectedProfile='';
  c.nativePowerProfileId='';
  assert(c.nativeActivateProfile('local'));
  assert.deepEqual(c.calls.pop(),['connect','local','rule']);
  c.nativeView.connected=true;
  c.nativeView.state='connected';
  c.nativeView.activeId='local';
  c.nativeSelectedProfile='managed';
  assert(c.nativeToggleConnection());
  assert.deepEqual(c.calls.pop(),['disconnect','','']);
  c.nativeView.connected=false;
  c.nativeView.state='disconnected';
  c.nativeView.activeId='';
  c.nativeView.lastProfileId='managed';
  assert(c.nativeToggleConnection());
  assert.deepEqual(c.calls.pop(),['connect','local','rule']);
  assert.equal(c.nativeSelectedProfile,'managed');
});
test('settings opens and reads helper inventory without runtime mutation, locale reuses existing persistence',()=>{
  const c=context();assert(c.openSettings());assert.equal(c.page,'settings');assert.equal(c.nativeFlick.contentY,0);assert.deepEqual(c.calls,[['desktop-capabilities']]);
  assert.match(source,/id: nativeLanguageRow[^\n]*onAction: root.cycleLanguageSetting\(\)/);
});
test('familiar header, truthful states, same-height focusable controls and no outer power box',()=>{
  const section=source.slice(source.indexOf('id: nativeHeader'),source.indexOf('id: nativeSettingsBack'));
  assert.match(section,/PanelHero/);assert.match(section,/title: "OmaVLESS"/);assert.match(section,/native.state./);
  assert.equal((section.match(/size: nativeHeader.controlHeight/g)||[]).length,1);
  assert.match(section,/height: nativeHeader.controlHeight/);assert.match(section,/cursorRing: false/);assert.match(section,/Keys.onReturnPressed/);
  assert(!source.includes('vless.nativeOwner ? "?"'));
});
test('private names stay plaintext and selected row exposes managed-safe actions',()=>{
  const section=source.slice(source.indexOf('id: nativeProfiles'),source.indexOf('AdvancedDiagnostics {'));
  assert.match(section,/subscription.name; textFormat: Text.PlainText/);
  assert.match(section,/profile.name : ""\s+textFormat: Text.PlainText/);
  for(const id of ['rowRename','rowPin','rowDelete','rowQr','rowEdit'])assert(section.includes('id: '+id));
  assert.equal(context().nativeRecord(managed).managed,true);assert.equal(context().nativeRecord(standalone).managed,false);
  assert.match(section,/nativeProfileActions.canAct && !nativeProfileActions.record.managed/);
});
test('compact import and dock actions retain tooltips and keyboard targets',()=>{
  for(const id of ['nativeImportClipboard','nativeImportFile'])
    assert.match(source,new RegExp('OmaNavigationButton \\{ id: '+id+';[^\\n]*tooltipText:[^\\n]*focusable: true'));
  for(const id of ['rowRename','rowPin','rowDelete','rowQr','rowEdit'])
    assert.match(source,new RegExp('OmaNavigationButton \\{ id: '+id+';[^\\n]*tooltipText:[^\\n]*focusable: true'));
  assert(source.includes('[rowPin, rowRename, rowEdit, rowQr, rowExport, rowDetails, rowDelete]'));
});
test('subscription detail navigation is local and clears search without changing connection',()=>{
  const c=context();assert(c.openSubscriptions());assert.equal(c.page,'subscriptions');assert.equal(c.nativeFlick.contentY,0);
  c.profileFilter='absent';assert.equal(c.browseNativeSubscription('missing'),false);
  assert(c.browseNativeSubscription('sub'));assert.equal(c.page,'subscription');assert.equal(c.profileFilter,'');
  assert.equal(c.nativeSubscriptionId,'sub');assert.equal(c.nativeCursor,-1);assert.equal(c.nativeFlick.contentY,0);
  assert.equal(c.nativeRows.length,1);assert.equal(c.nativeRows[0].profile.id,'managed');assert.equal(c.calls.length,0);
});
test('two equal-name subscriptions isolate detail search servers and action targets by id',()=>{
  const c=context();c.nativeCatalog.subscriptions.push({id:'sub-two',name:'Synthetic'});
  c.nativeCatalog.profiles.push({...managed,id:'managed-two',subscriptionId:'sub-two',name:'Match two'});
  const actions=[];c.vless.requestNativeSubscriptionAction=(...args)=>actions.push(args);c.vless.startNativeSubscription=(...args)=>actions.push(args);c.vless.batch.start=(...args)=>actions.push(args);
  for(const [id,server] of [['sub','managed'],['sub-two','managed-two']]){
    assert(c.browseNativeSubscription(id));assert.equal(c.nativeSubscription.id,id);assert.equal(c.nativeRows.length,1);assert.equal(c.nativeRows[0].profile.id,server);
    c.profileFilter='MATCH';assert.equal(c.nativeRows.length,1);c.profileFilter='Local';assert.equal(c.nativeRows.length,0);c.profileFilter='';
    c.editSubscription(c.nativeSubscription);assert.equal(actions.pop()[0],id);
    assert(c.requestNativeSubscriptionDelete(c.nativeSubscription));assert.equal(c.pendingSubscriptionDelete.id,id);
    const line=source.split('\n').find(line=>line.includes('id: nativeSubscriptionRefresh;'));
    vm.runInContext(line.match(/onClicked: (.*?) \}$/)[1],c);assert.equal(actions.pop()[1],id);
  }
  assert.equal(c.calls.length,0);
});
test('pending delete identity does not retarget when viewing another subscription',()=>{
  const c=context();c.nativeCatalog.subscriptions.push({id:'sub-two',name:'Synthetic'});c.browseNativeSubscription('sub');
  c.requestNativeSubscriptionDelete(c.nativeSubscription);const pending=c.pendingSubscriptionDelete;c.browseNativeSubscription('sub-two');
  assert.equal(c.pendingSubscriptionDelete,pending);assert.equal(pending.id,'sub');assert.equal(pending.instanceId,'instance');assert.equal(pending.revision,4);
});
test('deleted selected subscription returns overview and clears detail/search without mutations',()=>{
  const c=context();c.browseNativeSubscription('sub');c.profileFilter='private-search';
  c.syncNativeOnboarding=()=>{}; // Independently exercised by test-native-onboarding.js.
  c.nativeCatalog.subscriptions=[];c.vless.nativeSnapshot={instanceId:'instance',revision:5,subscriptions:[],profiles:[standalone],desired:{connected:false},lastProfileId:'local'};
  const start=source.indexOf('    function onNativeCatalogChanged() {'),end=source.indexOf('\n    }',start)+6;
  vm.runInContext(source.slice(start,end),c);c.onNativeCatalogChanged();
  assert.equal(c.page,'subscriptions');assert.equal(c.nativeSubscriptionId,'');assert.equal(c.nativeSubscription,null);assert.equal(c.profileFilter,'');assert.equal(c.calls.length,0);
});
test('detail arrows and Enter act only on selected subscription servers',()=>{
  const c=context();c.browseNativeSubscription('sub');c.moveNativeCursor(1);assert.equal(c.nativeSelectedProfile,'managed');c.activateNativeCursor();
  assert.deepEqual(c.calls.pop(),['connect','managed','rule']);c.openSubscriptions();assert.equal(c.page,'subscriptions');assert.equal(c.nativeSubscriptionId,'');
  c.activateNativeCursor();assert.equal(c.calls.length,0);
});
test('main subscription refresh targets its own group without navigation or profile selection',()=>{
  const from=source.indexOf('id: nativeGroupRefresh\n'),to=source.indexOf('\n                    }',from);
  const button=source.slice(from,to);
  assert(from>0&&to>from);
  assert.match(button,/size: Style.space\(24\)/);
  assert.match(button,/tooltipText: root.textFor\("subscriptions.refresh_servers"\)/);
  assert.match(button,/focusable: true/);
  assert(source.includes(': [nativeGroup, nativeGroupRefresh]'));
  const enabled=button.match(/enabled: ([^\n]+)/)[1],clicked=button.match(/onClicked: ([^\n]+)/)[1];
  for(const id of ['sub','sub-two'])for(const available of [true,false])for(const batch of [true,false])for(const leaf of [true,false]){
    const calls=[],c=vm.createContext({nativeRow:{isProfile:leaf,modelData:{subscription:{id,name:'Same name'}}},
      vless:{batch:{canStart:available&&!batch,start:(...args)=>calls.push(args)}},
      nativeSubscriptionId:'different-detail',nativeSelectedProfile:'unrelated-profile'});
    c.enabled=vm.runInContext(enabled,c);vm.runInContext(clicked,c);
    assert.deepEqual(calls,available&&!batch&&!leaf?[['subscriptions',id]]:[]);
    assert.equal(c.nativeSubscriptionId,'different-detail');assert.equal(c.nativeSelectedProfile,'unrelated-profile');
  }
});
test('overview has only open actions and detail owns one refresh edit delete set',()=>{
  const from=source.indexOf('id: nativeSubscriptions\n'),to=source.indexOf('id: nativeSubscriptionRefresh;',from);
  const overview=source.slice(from,source.indexOf('          PlainText {',from));
  assert(!overview.includes('requestNativeSubscriptionAction'));assert(!overview.includes('nativeSubscriptionEdit'));assert(!overview.includes('nativeSubscriptionDelete'));
  assert(to>from);for(const id of ['nativeSubscriptionRefresh','nativeSubscriptionUsage','nativeSubscriptionEdit','nativeSubscriptionDelete'])assert.equal(source.split('id: '+id+';').length-1,1);
  assert.match(source,/page === "subscription" \? \[nativeSettingsBack, nativeSubscriptionTest, nativeSubscriptionSort, nativeSubscriptionRefresh, nativeSubscriptionUsage, nativeSubscriptionEdit, nativeSubscriptionDelete, nativeSearch\]/);
});
test('detail Back and both Escape routes return overview rather than closing panel',()=>{
  for(const route of ['control','catcher','back']){
    const c=context();c.browseNativeSubscription('sub');let closed=0;c.close=()=>closed++;c.Qt.Key_Escape=27;
    if(route==='control'){
      const from=source.indexOf('  function handlePanelControlKey(event) {'),to=source.indexOf('\n  }',from)+4;
      vm.runInContext(source.slice(from,to),c);const event={key:27,accepted:false};c.handlePanelControlKey(event);assert.equal(event.accepted,true);
    } else if(route==='catcher'){
      const from=source.indexOf('      onCloseRequested: {'),to=source.indexOf('\n      }',from)+8;
      vm.runInContext('this.closeRequested = function() '+source.slice(from,to).replace('      onCloseRequested: ',''),c);c.closeRequested();
    } else {
      const line=source.split('\n').find(line=>line.includes('id: nativeSettingsBack;'));
      vm.runInContext(line.match(/onClicked: (\{.*\}) \}$/)[1],c);
    }
    assert.equal(c.page,'subscriptions');assert.equal(c.nativeSubscriptionId,'');assert.equal(closed,0);assert.equal(c.calls.length,0);
  }
});
test('first Escape collapses an expanded chooser from search, row/dock or catcher without clearing query',()=>{
  for(const route of ['search','control','catcher']) {
    const c=context();c.browseNativeSubscription('sub');c.profileFilter='retain';
    c.nativeProtocolChoices.expanded=true;c.Qt.Key_Escape=27;
    if(route==='search') {
      const start=source.indexOf('id: nativeSearch'),from=source.indexOf('Keys.onEscapePressed: function(event) {',start);
      const to=source.indexOf('\n                }',from)+18;
      vm.runInContext('this.escape = '+source.slice(from,to).replace('Keys.onEscapePressed: ',''),c);
    } else if(route==='control') {
      const from=source.indexOf('  function handlePanelControlKey(event) {'),to=source.indexOf('\n  }',from)+4;
      vm.runInContext(source.slice(from,to),c);c.escape=c.handlePanelControlKey;
    } else {
      const from=source.indexOf('      onCloseRequested: {'),to=source.indexOf('\n      }',from)+8;
      vm.runInContext('this.escape = function() '+source.slice(from,to).replace('      onCloseRequested: ',''),c);
    }
    c.escape({key:27,accepted:false});assert.equal(c.nativeProtocolChoices.expanded,false);
    assert.equal(c.profileFilter,'retain');assert.equal(c.page,'subscription');
    c.escape({key:27,accepted:false});
    if(route==='search') { assert.equal(c.profileFilter,'');assert.equal(c.page,'subscription'); }
    else assert.equal(c.page,'subscriptions');
    assert.equal(c.calls.length,0);
  }
  const c=context();c.nativeProtocolChoices.expanded=true;c.modalInputActive=true;
  assert.equal(c.collapseNativeProtocolChooser(),false);assert(c.nativeProtocolChoices.expanded);
});
test('arrow selection is local; Enter uses fenced native actions or toggles a group',()=>{
  const c=context();c.moveNativeCursor(1);assert.equal(c.nativeCursor,0);assert.equal(c.calls.length,0);
  c.activateNativeCursor();assert.deepEqual(c.calls.pop(),['connect','local','rule']);
  c.nativeView.connected=true;c.nativeView.state='connected';c.nativeView.activeId='local';
  c.activateNativeCursor();assert.deepEqual(c.calls.pop(),['disconnect','','']);
  c.moveNativeCursor(1);c.activateNativeCursor();assert.equal(c.nativeExpanded.sub,true);assert.equal(c.calls.length,0);
  c.moveNativeCursor(1);assert.equal(c.nativeSelectedProfile,'managed');c.vless.nativeCanAct=false;c.activateNativeCursor();assert.equal(c.calls.length,0);
  c.page='settings';const before=c.nativeCursor;c.moveNativeCursor(-1);c.activateNativeCursor();assert.equal(c.nativeCursor,before);
});
test('keyboard activation retains the selected identity across inventory reorder',()=>{
  const c=context();c.scrollPanelControlIntoView=()=>{};
  const other={...standalone,id:'other',name:'Other'};
  c.nativeCatalog.profiles=[standalone,other];c.nativeCatalog.subscriptions=[];
  c.moveNativeCursor(1);assert.equal(c.nativeSelectedProfile,'local');
  c.nativeCatalog.profiles=[other,standalone];
  c.activateNativeCursor();assert.deepEqual(c.calls,[['connect','local','rule']]);
  assert.equal(c.nativeSelectedProfile,'local');
});
test('ordinary snapshot polling preserves a group keyboard target without profile selection',()=>{
 for(const selected of ['', 'local']) {
  const c=context();c.nativeSelectedProfile=selected;
  const index=c.nativeRows.findIndex(row=>row.kind==='subscription');assert(index>=0);
  c.setNativeCursor(index);const target=JSON.stringify(c.nativeCursorTarget);
  c.syncNativeOnboarding=()=>{};
  c.vless.nativeSnapshot={instanceId:'instance',revision:4,subscriptions:c.nativeCatalog.subscriptions,profiles:c.nativeCatalog.profiles};
  const start=source.indexOf('    function onNativeSnapshotChanged() {'),end=source.indexOf('\n    }',start)+6;
  vm.runInContext(source.slice(start,end),c);c.onNativeSnapshotChanged();
  assert.equal(c.nativeCursor,index);assert.equal(JSON.stringify(c.nativeCursorTarget),target);
  assert.equal(c.nativeSelectedProfile,selected);c.activateNativeCursor();
  assert.equal(c.nativeExpanded.sub,true);assert.equal(c.calls.length,0);
 }
});
test('removed keyboard selection never activates the replacement row or last profile',()=>{
  const c=context();c.scrollPanelControlIntoView=()=>{};
  const other={...standalone,id:'other',name:'Other'};
  c.nativeCatalog.profiles=[standalone,other];c.nativeCatalog.subscriptions=[];
  c.moveNativeCursor(1);
  c.nativeCatalog.profiles=[other];
  c.vless.nativeSnapshot={profiles:[other],subscriptions:[],desired:{connected:false},lastProfileId:'other'};
  c.syncNativeOnboarding=()=>{};
  const start=source.indexOf('    function onNativeCatalogChanged() {'),end=source.indexOf('\n    }',start)+6;
  vm.runInContext(source.slice(start,end),c);c.onNativeCatalogChanged();
  c.activateNativeCursor();c.nativeToggleConnection();
  assert.equal(c.nativeSelectedProfile,'');assert.equal(c.calls.length,0);
});
test('transition, missing and stale cursor never connect',()=>{
  const c=context();c.nativeCursor=999;c.activateNativeCursor();assert.equal(c.calls.length,0);
  c.nativeCursor=0;c.nativeView.state='starting';c.activateNativeCursor();assert.equal(c.calls.length,0);
  c.nativeView.state='disconnected';c.nativeCatalog.profiles=[{...standalone,missing:true}];c.activateNativeCursor();assert.equal(c.calls.length,0);
});
test('settings and subscriptions use native metadata, no legacy mutations',()=>{
  const section=source.slice(source.indexOf('id: nativeFlick'),source.indexOf('AdvancedDiagnostics {'));
  assert.match(section,/id: nativeSubscriptions/);assert.match(section,/root.nativeCatalog.subscriptions/);
  assert.match(section,/root.nativeModeLabel\("rule"\)/);
  assert(!section.includes('vless.useRoutingPreset('));
  assert.match(section,/onClicked: vless.batch.start\("subscriptions"\)/);
  assert.match(source,/\|\| nativeSearch\.activeFocus/);
});
test('refresh-order null facts remain unavailable rather than throwing',()=>{
  const start=source.indexOf('  function nativeLocalStatus('),end=source.indexOf('\n  }',start)+4;
  const c=vm.createContext({vless:{nativeFactsCurrent:true,nativeObservation:null},textFor:key=>key});
  vm.runInContext(source.slice(start,end),c);
  assert.equal(c.nativeLocalStatus(),'native.localUnverified');
  c.vless.nativeObservation={facts:null};assert.equal(c.nativeLocalStatus(),'native.localUnverified');
  c.vless.nativeObservation.facts={ownedCoreRunning:false,visibleTunCount:0};assert.equal(c.nativeLocalStatus(),'native.localStopped');
});
test('focused native controls route arrows back to the list without stealing search input',()=>{
  const start=source.indexOf('  function handleNativeNavigationKey('),end=source.indexOf('\n  }',start)+4;
  const calls=[];
  const c=vm.createContext({vless:{nativeOwner:true},nativeSearch:{activeFocus:false},modalInputActive:false,page:'main',
    Qt:{Key_Up:1,Key_Down:2,Key_Tab:3,Key_Backtab:4,Key_Escape:5},
    moveNativeCursor:d=>calls.push(['move',d]),focusPanelControl:d=>calls.push(['tab',d]),
    keyCatcher:{forceActiveFocus:()=>calls.push(['focus'])},handlePanelControlKey:()=>calls.push(['control'])});
  c.root=c;vm.runInContext(source.slice(start,end),c);
  for(const [key,d] of [[1,-1],[2,1]]){const event={key,accepted:false};c.handleNativeNavigationKey(event);assert(event.accepted);assert.deepEqual(calls.splice(0),[['move',d],['focus']]);}
  c.page='settings';c.handleNativeNavigationKey({key:2});assert.deepEqual(calls.splice(0),[['tab',1]]);
  c.nativeSearch.activeFocus=true;const input={key:1,accepted:false};c.handleNativeNavigationKey(input);assert(!input.accepted);assert.equal(calls.length,0);
  c.nativeSearch.activeFocus=false;c.modalInputActive=true;c.handleNativeNavigationKey({key:2});assert.equal(calls.length,0);
  assert.match(source,/id: nativeFlick\s+Keys.onPressed: function\(event\) \{ root.handleNativeNavigationKey\(event\) \}/);
});
test('native latency sort is opt-in, preserves active/favorite and puts failed checks last',()=>{
 const c=context();c.nativeSubscriptionId='sub';c.subscriptionSortModes={sub:'pingAsc'};
 const values={slow:{reachable:true,latencyMs:90},fast:{reachable:true,latencyMs:10},failed:{reachable:false,latencyMs:-1}};
 c.vless.batch.probeResult=id=>values[id]||null;
 const rows=['failed','slow','fast'].map(id=>({id,name:id,favorite:false}));
 assert.deepEqual(Array.from(c.sortNativeProbeProfiles(rows,'sub'),p=>p.id),['fast','slow','failed']);
 c.sortNativeProbeResults();assert.deepEqual(Array.from(c.sortNativeProbeProfiles(rows,'sub'),p=>p.id),['slow','fast','failed']);
 c.nativeView.activeId='failed';assert.equal(c.sortNativeProbeProfiles(rows,'sub')[0].id,'failed');
 assert(source.includes('id: nativeSubscriptionTest'));assert(source.includes('id: nativeSubscriptionSort'));
 assert(source.includes('root.nativeProbeLabel(nativeRow.profile.id)'));
});
test('main has immediate equal-width mode actions before traffic and profiles',()=>{
  assert(!source.includes('root.textFor("native.main.modeLabel")'));
  assert(!source.includes('text: root.nativeModeLabel(root.nativeView.mode)'));
  const modes=source.slice(source.indexOf('id: nativeModeButtons'),source.indexOf('PanelSectionHeader',source.indexOf('id: nativeModeButtons')));
  assert(modes.includes('visible: (root.page === "main" && root.runtimePanelState === "") || root.page === "settings"'));
  assert(source.indexOf('id: nativeModeButtons')<source.indexOf('id: nativeTrafficSection'));
  for(const [id,mode] of [['nativeGlobal','global'],['nativeRule','rule'],['nativeDirect','direct']]) {
    const line=modes.split('\n').find(s=>s.includes('id: '+id+';'));
    assert(line);assert(line.includes('Layout.preferredWidth: 1'));assert(line.includes('focusable: true'));
    assert(line.includes('foreground: root.nativeView.modeConfirmed && root.nativeView.mode === "'+mode+'" ? Commons.Color.accent : root.foreground'));
    if (mode === 'rule') {
      assert(line.includes('vless.nativeSnapshot.routing.storedPreset === ""'));
      assert(line.includes('onClicked: root.requestRoutingMode("rule")'));
    } else {
      assert(line.includes('enabled: vless.nativeCanAct && root.nativeView.mode !== "'+mode+'"'));
      assert(line.includes('onClicked: vless.requestNativeAction("mode", "", "'+mode+'")'));
    }
  }
  assert(!source.includes('nativeModeSetting'));
  assert.match(source,/nativePowerControl, nativeGlobal, nativeRule, nativeDirect/);
});
test('profile frame is square padded content under the existing single scroller',()=>{
  const frame=source.slice(source.indexOf('id: nativeProfilesFrame'),source.indexOf('AdvancedDiagnostics {'));
  assert.match(frame,/radius: 0/);assert.match(frame,/borderSpec: Border.flat/);
  assert.match(frame,/implicitHeight: nativeProfilesContent.implicitHeight \+ Style.space\(20\)/);
  assert.match(frame,/nativeProfilesFrame.width - Style.space\(20\)/);
  assert(frame.includes('id: nativeSearch'));assert(frame.includes('id: nativeProfiles'));
  assert(!/Flickable\s*\{|ScrollView\s*\{/.test(frame));
});
test('restored checks follow traffic without claiming connection health',()=>{
  assert.match(source,/readonly property bool showMainConnectionTest: checksExpanded/);
  assert.match(source,/readonly property bool showMainLatencySection: checksExpanded/);
  const start=source.indexOf('id: nativeConnectionTestSection');
  const ping=source.indexOf('id: nativeLatencySection');
  const block=source.slice(start,ping);
  assert(source.indexOf('id: nativeTrafficSection')<start);
  assert(start<ping&&ping<source.indexOf('id: nativeProfilesFrame'));
  assert.match(block,/visible: root.showMainConnectionTest && root.page === "main" && root.nativeView.connected/);
  assert(block.includes('onClicked: vless.startNativeConnectionTest()'));
  assert(block.includes('vless.nativeTestStatus || "idle"'));
  assert(block.includes('vless.nativeCanAct && !vless.nativeTestRunning'));
  assert(block.includes('vless.nativeTestResult.https && vless.showExitIp'));
  assert(source.includes('onClicked: vless.testNativePing()'));
});
test('settings sections group related controls in a stable visual order',()=>{
  const region=source.slice(source.indexOf('id: nativeColumn'),source.indexOf('AdvancedDiagnostics {'));
  const order=['id: nativeAppStartupRow','id: startupPrompt','settings.appearance','id: nativeLanguageRow','settings.connections','id: nativeModeButtons','id: nativeRoutingPresetSetting','id: nativeRoutingToolsSetting','id: nativeProvidersRefresh','id: nativeSubscriptionsSetting','settings.setup_startup','id: nativeCoreSetupRow','id: nativeOnboardingSetting','id: nativeHelpersRefresh','settings.diagnostics_privacy','id: nativeDiagnosticsSetting','id: nativeSupportSetting','id: nativeSupportCopy','id: nativeSupportSave','id: nativeExitIpSetting','settings.application','id: nativeQuitSetting'];
  let previous=-1;for(const marker of order){const at=region.indexOf(marker);assert(at>previous,marker);previous=at;}
});
test('Settings footer uses only installed public plugin metadata after Quit',()=>{
  const start=source.indexOf('  readonly property string releaseCredit: {');
  const end=source.indexOf('\n  }',start)+4;
  assert(start>0&&end>start);
  const expression=source.slice(start,end).replace('readonly property string releaseCredit:','function releaseCredit()');
  const c=vm.createContext({releaseManifest:{version:'0.9.7-rc.1',author:'kdk'},locale:'en',textFor:(key,values)=>i18n.translate(key,c.locale,values)});
  vm.runInContext(expression,c);
  assert.equal(c.releaseCredit(),'OmaVLESS 0.9.7-rc.1 · by kdk');
  c.locale='ru';assert.equal(c.releaseCredit(),'OmaVLESS 0.9.7-rc.1 · автор: kdk');
  for(const metadata of [null,{}, {version:'0.9.7-rc.1'}, {version:'../../secret',author:'kdk'}, {version:'0.9.7-'+('x'.repeat(40)),author:'kdk'}, {version:'0.9.7-rc.1',author:'<b>'}]){
    c.releaseManifest=metadata;assert.equal(c.releaseCredit(),'');
  }
  assert.match(source,/property var releaseManifest: null/);
  assert.match(source,/path: String\(Qt\.resolvedUrl\("\.\.\/manifest\.json"\)\)/);
  assert.match(source,/if \(raw\.length > 8192\)/);
  assert.match(source,/onLoadFailed: root\.releaseManifest = null/);
  const quit=source.indexOf('id: nativeQuitSetting');
  const footerId=source.indexOf('id: nativeReleaseCredit',quit);
  const footer=source.indexOf('text: root.releaseCredit',quit);
  const next=source.indexOf('visible: root.page === "subscriptions"',quit);
  assert(quit<footerId&&footerId<footer&&footer<next);
  assert.match(source.slice(quit,next),/textFormat: Text.PlainText/);
  assert.match(source.slice(quit,next),/font.pixelSize: Style.font.caption/);
  assert.match(source,/target === nativeQuitSetting\.focusTarget && nativeReleaseCredit\.visible/);
});
test('native Settings Tab order follows visual action order without hidden Test',()=>{
  const from=source.indexOf('  function panelTabTargets()'),to=source.indexOf('\n  function availablePanelTabTargets()',from);
  const names=Array.from(new Set(source.slice(from,to).match(/\bnative[A-Z]\w*/g)));
  const c=vm.createContext({page:'settings',startupPrompt:{focusTargets:()=>['startupSwitch']},vless:{nativeOwner:true},showMainConnectionTest:false,showMainLatencySection:false});
  c.root=c;c.bootstrapRequired=false;
  for(const name of names)c[name]={focusTarget:name,count:0};
  c.nativeSupportSetting.exportFocusTarget='nativeSupportSave';
  c.nativeSettingsBack='back';c.nativeRefresh='refresh';c.nativeGlobal='global';c.nativeRule='rule';c.nativeDirect='direct';
  c.nativeDnsDefault='dns-default';c.nativeDnsGoogle='dns-google';c.nativeDnsCloudflare='dns-cloudflare';
  c.recordedTrafficSetting={focusTargets:['stats-toggle','stats-check','stats-reset']};
  vm.runInContext(source.slice(from,to),c);
  const result=Array.from(c.panelTabTargets());
  assert.deepEqual(result.slice(0,31),['back','refresh','nativeAppStartupRow','startupSwitch','nativeLanguageRow','nativeThroughputSetting','global','rule','direct','nativeRoutingPresetSetting','dns-default','dns-google','dns-cloudflare','stats-toggle','stats-check','stats-reset','nativeRoutingToolsSetting','nativeProvidersRefresh','nativeSubscriptionsSetting','nativeCoreSetupRow','nativeOnboardingSetting','nativeHelpersRefresh','nativeFileImportRow','nativeProfileEditorRow','nativeQrExportRow','nativeDiagnosticsSetting','nativeHelpSetting','nativeSupportSetting','nativeSupportSave','nativeExitIpSetting','nativeQuitSetting']);
  assert(!result.includes(c.nativeOpenAppButton));
  assert(!result.includes(c.nativeTestButton));
});
test('native text uses explicit theme font roles rather than the oversized default',()=>{
  const region=source.slice(source.indexOf('id: nativeColumn'),source.indexOf('AdvancedDiagnostics {'));
  const texts=region.match(/PlainText \{[^{}]*(?:\{[^{}]*\}[^{}]*)*\}/g)||[];
  assert(texts.length>20);
  for(const block of texts){assert(block.includes('font.family: root.fontFamily'));assert.match(block,/font.pixelSize: Style.font\.(body|caption|title|display)/);}
});
test('Settings has one report card and keeps diagnostics and developer notes out of ordinary rows',()=>{
  const section=source.slice(source.indexOf('id: nativeColumn'),source.indexOf('AdvancedDiagnostics {'));
  for(const key of ['native.main.unavailable','native.core.scope','native.settings.healthScope','nativeLocalStatus()'])assert(!section.includes(key));
  assert.equal((section.match(/root.textFor\("native.support.scope"\)/g)||[]).length,1);
  assert(!section.includes('nativeSupportExportSetting'));
  assert.match(section,/id: nativeSupportCopy;[^\n]*enabled: vless.nativeFactsCurrent && !vless.nativeSupportBusy && !vless.copying;[^\n]*onClicked: vless.copyNativeConfigurationReport\(\)/);
  assert.match(section,/id: nativeSupportSave;[^\n]*enabled: vless.nativeCanAct && vless.nativeFileExportProcess === null;[^\n]*onClicked: root.requestReportExport\(\)/);
  const diagnostics=fs.readFileSync(path.join(__dirname,'../plugin/AdvancedDiagnostics.qml'),'utf8');
  assert(diagnostics.includes('page.nativeLocalSummary'));assert(diagnostics.includes('page.nativeSetupSummary'));assert(diagnostics.includes('native.settings.healthScope'));
  assert(source.includes('nativeLocalSummary: vless.nativeOwner ? root.nativeLocalStatus() : ""'));
});
test('ready desktop helpers show availability without a dead install button',()=>{
  for(const [id,missing] of [['nativeFileImportRow','!vless.nativeDesktopCapabilities.filePicker'],['nativeProfileEditorRow','!vless.nativeDesktopCapabilities.configEditorAvailable'],['nativeQrExportRow','!vless.nativeDesktopCapabilities.qrEncoderAvailable']]){
    const start=source.indexOf('id: '+id),end=source.indexOf('\n          }',start),row=source.slice(start,end);
    assert(row.includes('actionVisible: !!vless.nativeDesktopCapabilities && '+missing));
    assert(row.includes('onAction: vless.copyText('));
  }
});
console.log('native main panel: '+count+' passed');
