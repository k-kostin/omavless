// SPDX-License-Identifier: MIT
const {bindNativeTransport,transportExited}=require('./native-action-transport-fixture.js');
// Execute the actual production parser and Service methods with synthetic data.
const assert = require('node:assert/strict');
const fs = require('node:fs');
const path = require('node:path');
const vm = require('node:vm');
const parser = vm.createContext({});
vm.runInContext(fs.readFileSync(path.join(__dirname, '../plugin/NativeSnapshot.js'), 'utf8'), parser);
let count = 0;
function test(name, fn) { try { fn(); count++; } catch(e) { e.message = name + ': ' + e.message; throw e; } }
function profile() { return {version:1,protocol:'vless',server:'192.0.2.1',port:443,transport:'tcp',security:'tls',
  sni:'',flow:'',insecure:false,advancedXhttp:false,experimental:false,experimentalFeatures:[],
  compatibilityNote:'',credentialHint:'••••1234',suggestedName:'Synthetic'}; }
function frame(result={version:1,kind:'profile',profile:profile()}) {
  return JSON.stringify({api:'omavless.control',version:1,id:'preview',ok:true,revision:4,result});
}
function importScrollHarness() {
  const source=fs.readFileSync(path.join(__dirname,'../plugin/ImportPreviewPrompt.qml'),'utf8');
  const start=source.indexOf('  function reveal(');
  assert(start>=0);
  const queued=[];
  const context=vm.createContext({prompt:{visible:true},
    reviewScroll:{contentItem:{},contentY:80,height:100,contentHeight:400},
    Qt:{callLater:fn=>queued.push(fn)}});
  vm.runInContext(source.slice(start,source.indexOf('\n  }',start)+4),context);
  return {context,queued};
}
test('focused import controls scroll into the bounded viewport without overscroll',()=>{
  for(const [top,height,expected] of [[20,20,20],[160,20,80],[210,30,140],[-10,20,0],[390,30,300]]) {
    const {context,queued}=importScrollHarness();
    context.reveal({activeFocus:true,height,mapToItem:()=>({y:top})});
    assert.equal(context.reviewScroll.contentY,80,'layout is deferred');
    assert.equal(queued.length,1);queued[0]();
    assert.equal(context.reviewScroll.contentY,expected);
  }
});
test('deferred import reveal cannot move a hidden or newly unfocused surface',()=>{
  for(const hidden of [false,true]) {
    const {context,queued}=importScrollHarness();
    const control={activeFocus:true,height:30,mapToItem:()=>{throw Error('stale control used');}};
    context.reveal(control);
    if(hidden) context.prompt.visible=false;else control.activeFocus=false;
    queued[0]();assert.equal(context.reviewScroll.contentY,80);
  }
});
test('actual managed preview warning explains refusal before unchanged explicit Save',()=>{
  const source=fs.readFileSync(path.join(__dirname,'../plugin/ImportPreviewPrompt.qml'),'utf8');
  const binding=source.match(/text: (prompt.nativeCredential \? (?:prompt.textFor|prompt.managedWarning)[^\n]+)/);
  assert(binding);
  const i18n=vm.createContext({});
  vm.runInContext(fs.readFileSync(path.join(__dirname,'../plugin/I18n.js'),'utf8'),i18n);
  for(const locale of ['en','ru']) {
    const p={...profile(),protocol:'wireguard',transport:'udp',security:'wireguard',
      credentialHint:'••••',experimental:true,compatibilityNote:'managed_ipv4_only'};
    const c=harness();sourced(c,'synthetic-unchanged-config');
    c.nativeImportPreview.running=false;c.finishNativeImportPreview(0,frame({version:1,kind:'profile',profile:p}));
    const prompt={nativeCredential:true,preview:c.importPreview,textFor:key=>i18n.translate(key,locale,{})};
    const context=vm.createContext({prompt,NativeSnapshot:parser});
    const start=source.indexOf('  function managedWarning(');
    if(start>=0) vm.runInContext(source.slice(start,source.indexOf('\n  }',start)+4),context);
    if(context.managedWarning) prompt.managedWarning=context.managedWarning;
    const warning=vm.runInContext(binding[1],context);
    assert(warning.includes(locale==='en'?'Cannot connect: IPv4 is required.':'Подключение недоступно: требуется IPv4.'));
    assert(!warning.includes('synthetic-unchanged-config'));
    assert(c.confirmNativeImport('Kept'));
    assert.equal(c.nativePending.action,'profile-import');
    assert.equal(c.actionTransport.request.input,'Kept\nsynthetic-unchanged-config');
  }
});
test('managed reasons are a finite localized projection, never raw backend text',()=>{
  const i18n=vm.createContext({});
  vm.runInContext(fs.readFileSync(path.join(__dirname,'../plugin/I18n.js'),'utf8'),i18n);
  for(const code of ['managed_ipv4_only','managed_keepalive_range','managed_header_ranges',
      'managed_legacy_headers','managed_padding','managed_legacy_padding','managed_junk_budget',
      'managed_special_junk','managed_numeric_parameters']) {
    assert.equal(parser.managedImportNoteKey(code),'import.'+code);
    for(const locale of ['en','ru']) {
      const text=i18n.translate(parser.managedImportNoteKey(code),locale,{});
      assert(!text.includes('import.') && text.length<160);
      assert(text.includes(locale==='en'?'You can still save':'можно сохранить'));
    }
  }
  for(const note of ['private-sentinel\nsecret','import.managed_ipv4_only','__proto__',
      '<script>private-sentinel</script>',null,[],{},true,7]) {
    assert.equal(parser.managedImportNoteKey(note),'import.managed_unavailable');
    assert(!i18n.translate(parser.managedImportNoteKey(note),'en',{}).includes('private-sentinel'));
  }
  for(const note of ['',undefined]) assert.equal(parser.managedImportNoteKey(note),'import.managed_scope');
  const p={...profile(),protocol:'amneziawg',transport:'udp',security:'wireguard',credentialHint:'••••',
    experimental:true,compatibilityNote:'managed_ipv4_only'};
  assert.equal(parser.parseImportPreview(frame({version:1,kind:'profile',profile:p}),5),null);
  for(const note of ['x'.repeat(1001),false,{},null])
    assert.equal(parser.parseImportPreview(frame({version:1,kind:'profile',profile:{...p,compatibilityNote:note}}),4),null);
  const c=harness();sourced(c);c.nativeImportPreview.running=false;
  c.finishNativeImportPreview(0,frame({version:1,kind:'profile',profile:p}));
  c.cancelNativeImport();
  assert.equal(c.nativePending,null);
  assert.equal(c._nativePreviewContext,null);
});
test('bundle review bounds details while preserving fixed actions and readable controls',()=>{
  const source=fs.readFileSync(path.join(__dirname,'../plugin/BundleImportPrompt.qml'),'utf8');
  assert(source.includes('height: Math.min('));
  assert(source.includes('readonly property alias flickable: detailsScroll'));
  const start=source.indexOf('      Flickable {');
  const actions=source.indexOf('        id: actions');
  assert(start>=0 && actions>start);
  assert(source.slice(start,actions).includes('clip: true'));
  assert(source.slice(start,actions).includes('ScrollBar.vertical: OmaScrollBar'));
  assert(source.slice(actions).includes('foreground: Commons.Color.foreground'));
  assert(source.slice(source.indexOf('id: save')).includes('foreground: enabled ? Commons.Color.accent : Commons.Color.foreground'));
  const fnStart=source.indexOf('  function scrollDetails('),fnEnd=source.indexOf('\n  }',fnStart)+4;
  assert(fnStart>=0 && fnEnd>fnStart);
  const c=vm.createContext({detailsScroll:{height:200,contentHeight:500,contentY:0}});
  vm.runInContext(source.slice(fnStart,fnEnd),c);
  c.scrollDetails(160);assert.equal(c.detailsScroll.contentY,160);
  c.scrollDetails(1000);assert.equal(c.detailsScroll.contentY,300);
  c.scrollDetails(-1000);assert.equal(c.detailsScroll.contentY,0);
  c.detailsScroll.contentHeight=100;c.scrollDetails(160);assert.equal(c.detailsScroll.contentY,0);
});
test('bundle reasons are closed, bounded and account for every skipped or duplicate entry',()=>{
  const result={version:1,kind:'bundle',counts:{accepted:1,duplicates:1,skipped:2},
    previewFingerprint:'a'.repeat(64),skipReasons:{duplicate:1,unsupported_field:1,unsupported_transport:1}};
  const parsed=parser.parseImportPreview(frame(result),4);
  assert(parsed);
  assert.equal(JSON.stringify(parsed.skipReasons),JSON.stringify(result.skipReasons));
  for(const bad of [{secret:3},{duplicate:true},{duplicate:3.5},{duplicate:-1},{duplicate:2},
      {duplicate:0,unsupported_field:3},[],null,{unsupported_field:'3'}])
    assert.equal(parser.parseImportPreview(frame({...result,skipReasons:bad}),4),null);
  assert.equal(parser.parseImportPreview(frame(result),5),null);
});
test('rejected import accepts only safe reasons on the current revision, never backend message data',()=>{
  const value={api:'omavless.control',version:1,id:'preview',ok:false,revision:4,
    error:{code:'invalid_argument',message:'private-sentinel',retryable:false,details:{importReasons:{unsupported_field:1}}}};
  assert.equal(JSON.stringify(parser.parseImportRejection(JSON.stringify(value),4)),JSON.stringify({unsupported_field:1}));
  assert(!JSON.stringify(parser.parseImportRejection(JSON.stringify(value),4)).includes('private-sentinel'));
  assert.equal(parser.parseImportRejection(JSON.stringify(value),5),null);
  for(const reasons of [{private:1},{duplicate:true},{duplicate:0},{duplicate:1.2},{duplicate:1025},{}])
    assert.equal(parser.parseImportRejection(JSON.stringify({...value,error:{...value.error,details:{importReasons:reasons}}}),4),null);
  assert.equal(parser.parseImportRejection(JSON.stringify({...value,error:{...value.error,code:'core_rejected'}}),4),null);
});
test('native preview schema accepts WG and AWG masked facts, rejects cross-family combinations',()=>{
  for(const protocol of ['wireguard','amneziawg']) {
    const p={...profile(),protocol,transport:'udp',security:'wireguard',experimental:true,
      credentialHint:'••••',experimentalFeatures:[protocol]};
    assert(parser.parseImportPreview(frame({version:1,kind:'profile',profile:p}),4));
    for(const change of [{security:'tls'},{transport:'tcp'},{credentialHint:'private-token'},
        {sni:'synthetic.invalid'},{insecure:true},{experimental:false}])
      assert.equal(parser.parseImportPreview(frame({version:1,kind:'profile',profile:{...p,...change}}),4),null);
  }
  assert.equal(parser.parseImportPreview(frame({version:1,kind:'profile',profile:{...profile(),security:'wireguard'}}),4),null);
});
test('native Preview and saved rows disclose managed scope without mislabeling WireGuard as TLS',()=>{
  const prompt=fs.readFileSync(path.join(__dirname,'../plugin/ImportPreviewPrompt.qml'),'utf8');
  const panel=fs.readFileSync(path.join(__dirname,'../plugin/Panel.qml'),'utf8');
  assert(prompt.includes('prompt.nativeCredential ? prompt.textFor("import.not_tls")'));
  assert(prompt.includes('prompt.nativeCredential ? prompt.managedWarning()'));
  assert(panel.includes('["wireguard", "amneziawg"].indexOf(nativeRow.profile.protocol) >= 0'));
  assert(panel.includes('root.textFor("import.managed_scope")'));
});
test('native authentication explanation wraps without changing provider-value elision',()=>{
  const prompt=fs.readFileSync(path.join(__dirname,'../plugin/ImportPreviewPrompt.qml'),'utf8');
  assert(prompt.includes('wrap: prompt.nativeCredential'));
  assert(prompt.includes('wrapMode: parent.modelData.wrap ? Text.WordWrap : Text.NoWrap'));
  assert(prompt.includes('elide: parent.modelData.wrap ? Text.ElideNone : Text.ElideMiddle'));
});
function harness() {
  const source = fs.readFileSync(path.join(__dirname,'../plugin/NativeImport.qml'),'utf8');
  const service = fs.readFileSync(path.join(__dirname,'../plugin/Service.qml'),'utf8');
  const c = vm.createContext({NativeSnapshot:parser,nativeOwner:true,nativeRuntimeUnavailable:false,nativeSnapshotFailed:false,
    nativeSnapshot:{instanceId:'instance-one',revision:4,lastKnownActual:'disconnected',
      desired:{connected:false,mode:'rule',generation:3},profiles:[{id:'existing-id',name:'Existing',missing:false,subscriptionId:''}]},
    nativeObservation:{instanceId:'instance-one',revision:4,lastKnownActual:'disconnected',
      desired:{connected:false,mode:'rule',generation:3},availability:'observed',manualRecoveryRequired:false},
    nativePending:null,nativeQuitting:false,nativeOutcomeUnknown:false,nativeActionCode:'',nativeImportCode:'',
    _nativeOperationSerial:0,_nativeImportContext:null,_nativeSourceContext:null,_nativePreviewContext:null,
    importPreview:{},nativeBundlePreview:null,bundleReady:0,nativeImportSource:{running:false},nativeImportPreview:{running:false},
    nativeActionProcess:{running:false},backendPath:'/synthetic/backend.sh',ready:[],subscriptionReady:[]});
  bindNativeTransport(c,service);
  c.ui = {profileReady: (...args) => c.ready.push(args), bundleReady: () => c.bundleReady++};
  c.openSubscription = (...args) => { c.subscriptionReady.push(['',...args]); return true; };
  for (const name of ['nativeFactsCurrent','nativeCanAct','nativeActionRunning','nativeImportBusy']) {
    const match = (name==='nativeImportBusy'?source:service).match(new RegExp('readonly property bool '+name+': ([\\s\\S]*?)(?=\\n  (?:property|readonly|function|$))'));
    assert(match, name);
    vm.runInContext('Object.defineProperty(this,"'+name+'",{get:function(){return ('+match[1].trim()+');}});',c);
  }
  for (const [file,names] of [[source,['canStartImport','cancelNativeImport','startNativeImport','startNativeImportText','nativeImportCurrent',
       'finishNativeImportSource','finishNativeImportPreview','confirmNativeImport','confirmNativeBundle']],
     [service,['isValidName','submitNativeImport','reconcileNativeAction']]]) {
    for(const name of names) {
      const start=file.indexOf('  function '+name+'('), end=file.indexOf('\n  }',start)+4;
      assert(start>=0 && end>start,name);vm.runInContext(file.slice(start,end),c);
    }
  }
  c.submit=c.submitNativeImport;
  return c;
}
function sourced(c, input='synthetic-private-link', kind='clipboard') {
  assert.equal(c.startNativeImport(kind),true);c.nativeImportSource.running=false;
  c.finishNativeImportSource(0,input,'');
}
test('bundle property notification publishes reasons together with counts',()=>{
  for(const accepted of [0,1]) {
    const c=harness(), notifications=[];
    let current=null;
    // QML bindings observe the property assignment, not later mutations of a
    // JavaScript object's members. Snapshot each delivered value immediately.
    Object.defineProperty(c,'nativeBundlePreview',{
      get:()=>current,
      set:value=>{current=value;notifications.push(JSON.parse(JSON.stringify(value)));}
    });
    sourced(c);
    c.nativeImportPreview.running=false;
    c.finishNativeImportPreview(0,frame({version:1,kind:'bundle',
      counts:{accepted,duplicates:1,skipped:1},previewFingerprint:'a'.repeat(64),
      skipReasons:{duplicate:1,unsupported_field:1}}));
    assert.equal(c.bundleReady,1);
    assert.deepEqual(notifications.filter(value=>value!==null),[
      {accepted,duplicates:1,skipped:1,skipReasons:{duplicate:1,unsupported_field:1}}
    ]);
    assert.equal(c.nativePending,null);
  }
});
function previewed(c, input='synthetic-private-link', kind='clipboard') {
  sourced(c,input,kind);c.nativeImportPreview.running=false;c.finishNativeImportPreview(0,frame());
}
function sourceStarted(c) {
  const source=fs.readFileSync(path.join(__dirname,'../plugin/NativeImport.qml'),'utf8');
  const start=source.indexOf('    onStarted: {',source.indexOf('id: nativeImportSource'));
  const body=source.slice(start+'    onStarted: {'.length,source.indexOf('\n    }',start));
  c.root=c;c.writes=[];c.write=text=>c.writes.push(text);
  vm.runInContext(body,c);
  assert.equal(c.stdinEnabled,false);
}
test('IPC file acquisition preserves literal bounded path only in private stdin',()=>{
  for(const value of ['/tmp/profile.conf','/tmp/a space.conf','/tmp/$(not-executed);file','/tmp/профиль.conf']) {
    const c=harness();assert(c.startNativeImport('file',value));
    assert.equal(c.nativeImportSource.command.join('|'),'bash|/synthetic/backend.sh|native-import-path');
    assert.equal(c.nativeImportSource.stdinEnabled,true);
    sourceStarted(c);assert.deepEqual(c.writes,[value]);assert.equal(c._nativeSourceContext.path,'');
    c.nativeImportSource.running=false;c.finishNativeImportSource(0,'synthetic-private-link','');
    c.nativeImportPreview.running=false;c.finishNativeImportPreview(0,frame());
    assert.equal(c.ready.length,1);assert.equal(c.ready[0][0],'native-file');assert.equal(c.nativePending,null);
    assert(!JSON.stringify(c._nativeImportContext).includes(value));
  }
});
test('IPC file acquisition rejects unsafe path and wrong input kind before launch',()=>{
  for(const value of ['',null,12,'relative','file:///tmp/input','/tmp/../input','/tmp/a\nb','/tmp/a\0b','/tmp/\ud800','/'+'я'.repeat(2048)]) {
    const c=harness();assert.equal(c.startNativeImport('file',value),false);
    assert.equal(c.nativeImportSource.running,false);assert.equal(c._nativeSourceContext,null);
  }
  assert.equal(harness().startNativeImport('clipboard','/tmp/input'),false);
});
test('cancel and stale admission never send path to helper',()=>{
  for(const change of [c=>c.cancelNativeImport(),c=>c.nativeSnapshot.revision++,c=>c.nativeOwner=false]) {
    const c=harness();c.startNativeImport('file','/tmp/private-filename');change(c);
    sourceStarted(c);assert.deepEqual(c.writes,[]);assert.equal(c._nativeSourceContext.path,'');
  }
});
test('IPC files reuse subscription confirmation and duplicate rejection',()=>{
  for(const duplicate of [false,true]) {
    const c=harness();c.startNativeImport('file','/tmp/subscription.txt');sourceStarted(c);
    c.nativeImportSource.running=false;c.finishNativeImportSource(0,'https://synthetic.invalid/token','');
    c.nativeImportPreview.running=false;
    c.finishNativeImportPreview(0,frame({version:1,kind:'subscription',suggestedName:'Subscription',duplicate}));
    assert.equal(c.subscriptionReady.length,duplicate?0:1);assert.equal(c.nativePending,null);
    assert.equal(c.nativeImportCode,duplicate?'duplicateSubscription':'');
  }
});
test('IPC handler reports confirmation only and does not invoke legacy replacement',()=>{
  const panel=fs.readFileSync(path.join(__dirname,'../plugin/Panel.qml'),'utf8');
  const start=panel.indexOf('    function importConfig(');
  const fn=panel.slice(start,panel.indexOf('\n    }',start)+6).replace('(path: string): string','(path)');
  for(const allowed of [true,false]) {
    const calls=[];const c=vm.createContext({vless:{imports:{openFile:(...args)=>{calls.push(args);return allowed;}}}});
    vm.runInContext(fn,c);
    assert.equal(c.importConfig('/tmp/private-name'),allowed?'ok: confirmation required':'error: native import unavailable');
    assert.deepEqual(calls,[['/tmp/private-name']]);
  }
});
test('UTF8 input bounds never truncate and reject NUL or malformed surrogate',()=>{
  for(const input of ['x','x'.repeat(32768),'я'.repeat(16384)]) assert.equal(parser.importInput(input),true);
  for(const input of ['',null,1,'x'.repeat(32769),'я'.repeat(16385),'bad\0value','\ud800']) assert.equal(parser.importInput(input),false);
});
test('exact private preview shape and supported variants',()=>{
  for(const protocol of ['vless','trojan','hysteria2','tuic']) {
    const p=profile();p.protocol=protocol;assert.equal(parser.parseImportPreview(frame({version:1,kind:'profile',profile:p}),4).profile.protocol,protocol);
  }
  assert.equal(parser.parseImportPreview(frame(),3),null);
  for(const [key,value] of [['port',1.5],['port',0],['port',65536],['insecure','false'],['server',''],['server','x'.repeat(254)],
    ['security','unknown'],['transport','unknown'],['credentialHint','raw-secret'],['experimentalFeatures',['x'.repeat(65)]],['extra','secret']]) {
    const p=profile();p[key]=value;assert.equal(parser.parseImportPreview(frame({version:1,kind:'profile',profile:p}),4),null);
  }
  for(const raw of ['not-json','x'.repeat(262145),JSON.stringify({...JSON.parse(frame()),extra:true}),
    JSON.stringify({...JSON.parse(frame()),ok:false}),JSON.stringify({...JSON.parse(frame()),revision:4.5})]) {
    assert.equal(parser.parseImportPreview(raw,4),null);
  }
});
test('clipboard and file contents use same classifier without exposing input in argv',()=>{
  for(const kind of ['clipboard','file']) {
    const c=harness(), before=JSON.stringify(c.nativeSnapshot);previewed(c,'private\ninput',kind);
    assert.equal(c.nativeImportSource.command[2],'native-import-'+kind);
    assert.equal(c._nativeImportContext.input,'private\ninput');
    assert.equal(c.importPreview.server,'192.0.2.1');assert.equal(c.ready.length,1);
    assert.deepEqual(c.ready[0],['native-'+kind,'Synthetic']);
    assert(!JSON.stringify(c.nativeImportSource.command).includes('private'));
    assert.equal(JSON.stringify(c.nativeSnapshot),before);
  }
});
test('cancellation invalidates late source and preview completions',()=>{
  const a=harness();a.startNativeImport('file');a.cancelNativeImport();a.nativeImportSource.running=false;
  a.finishNativeImportSource(0,'private-input','');assert.equal(a._nativeImportContext,null);assert.equal(a.nativeImportPreview.running,false);
  const b=harness();sourced(b);b.cancelNativeImport();b.nativeImportPreview.running=false;b.finishNativeImportPreview(0,frame());
  assert.equal(b.ready.length,0);assert.equal(b._nativeImportContext,null);
  const c=harness();c.startNativeImport('file');c.finishNativeImportSource(3,'','private-error');
  assert.equal(c.nativeImportCode,'');assert.equal(c._nativeImportContext,null);
});
test('stale revision instance and owner refuse source preview and confirmation',()=>{
  for(const change of [c=>c.nativeSnapshot.revision++,c=>c.nativeSnapshot.instanceId='new-instance',c=>c.nativeOwner=false]) {
    const a=harness();a.startNativeImport('clipboard');change(a);a.nativeImportSource.running=false;a.finishNativeImportSource(0,'private','');
    assert.equal(a.nativeImportCode,'stale');assert.equal(a.ready.length,0);
    const b=harness();sourced(b);change(b);b.nativeImportPreview.running=false;b.finishNativeImportPreview(0,frame());
    assert.equal(b.nativeImportCode,'stale');assert.equal(b.ready.length,0);
    const c=harness();previewed(c);change(c);assert.equal(c.confirmNativeImport('New'),false);assert.equal(c.nativePending,null);
  }
});
test('subscription classifications route clipboard/file to confirmation only, duplicates refuse',()=>{
  for(const kind of ['clipboard','file']) for(const duplicate of [false,true]) {
    const c=harness();sourced(c,' https://synthetic.invalid/token ',kind);c.nativeImportPreview.running=false;
    c.finishNativeImportPreview(0,frame({version:1,kind:'subscription',suggestedName:'Subscription',duplicate}));
    assert.equal(c.nativeImportCode,duplicate?'duplicateSubscription':'');
    assert.equal(c.subscriptionReady.length,duplicate?0:1);
    if(!duplicate)assert.deepEqual(c.subscriptionReady[0],['','Subscription','https://synthetic.invalid/token',kind]);
    assert.equal(c.ready.length,0);assert.equal(c._nativeImportContext,null);assert.equal(c.nativePending,null);
  }
});
test('helper and invalid input failures produce only fixed safe classifications',()=>{
  for(const [error,code] of [['File picker unavailable: install zenity, kdialog or yad','picker'],
    ['Clipboard unavailable: install wl-clipboard','clipboard'],['private://credential','source']]) {
    const c=harness();c.startNativeImport('clipboard');c.nativeImportSource.running=false;c.finishNativeImportSource(2,'private-output',error);
    assert.equal(c.nativeImportCode,code);assert.equal(c._nativeImportContext,null);assert.equal(c.ready.length,0);
  }
  for(const input of ['', 'я'.repeat(16385), '\ud800']) {
    const c=harness();sourced(c,input);assert.equal(c.nativeImportCode,'input');assert.equal(c.nativeImportPreview.running,false);
  }
});
test('Add rejects duplicates without replacement and confirmation preserves exact stdin retry',()=>{
  for(const name of ['Existing','','two\nlines','x'.repeat(81)]) {
    const c=harness();previewed(c);assert.equal(c.confirmNativeImport(name),false);assert.equal(c.nativePending,null);
  }
  const c=harness(), before=JSON.stringify(c.nativeSnapshot);previewed(c,'  private-input\n','file');
  assert.equal(c.confirmNativeImport('New <b>name</b>'),true);
  assert.equal(c.nativePending.action,'profile-import');assert.equal(c.actionTransport.request.input,'New <b>name</b>\n  private-input\n');
  assert.equal(c.nativeActionProcess.command.length,6);assert(!JSON.stringify(c.nativeActionProcess.command).includes('private-input'));
  assert.equal(c._nativeImportContext,null);assert.equal(JSON.stringify(c.importPreview),'{}');
  const saved=JSON.stringify(c.actionTransport.request);transportExited(c);c.nativeOutcomeUnknown=true;
  assert.equal(c.reconcileNativeAction(),true);assert.equal(JSON.stringify(c.actionTransport.request),saved);assert.equal(c.nativeActionProcess.stdinEnabled,true);
  assert.equal(JSON.stringify(c.nativeSnapshot),before);
});
test('direct entry uses canonical preview without acquisition, write or connection',()=>{
  const c=harness(), before=JSON.stringify(c.nativeSnapshot);
  assert(c.startNativeImportText('synthetic-private-link'));
  assert.equal(c.nativeImportSource.running,false);
  assert.equal(c.nativeImportPreview.running,true);
  assert.equal(c._nativePreviewContext.input,'synthetic-private-link');
  assert.equal(c.nativePending,null);
  c.nativeImportPreview.running=false;c.finishNativeImportPreview(0,frame());
  assert.deepEqual(c.ready[0],['native-entry','Synthetic']);
  assert.equal(JSON.stringify(c.nativeSnapshot),before);
  assert(c.confirmNativeImport('Typed'));
  assert.equal(c.actionTransport.request.input,'Typed\nsynthetic-private-link');
});
test('direct subscription entry requires confirmation and canonical duplicate decision',()=>{
  for(const duplicate of [false,true]) {
    const c=harness();assert(c.startNativeImportText('https://synthetic.invalid/token'));
    c.nativeImportPreview.running=false;
    c.finishNativeImportPreview(0,frame({version:1,kind:'subscription',suggestedName:'Subscription',duplicate}));
    assert.equal(c.subscriptionReady.length,duplicate?0:1);
    assert.equal(c.nativePending,null);
    assert.equal(c.nativeImportCode,duplicate?'duplicateSubscription':'');
  }
});
test('direct entry enforces bounds and refuses concurrent or stale work',()=>{
  for(const value of ['',null,'x'.repeat(32769),'я'.repeat(16385),'\ud800','bad\0value']) {
    const c=harness();assert.equal(c.startNativeImportText(value),false);
    assert.equal(c.nativeImportPreview.running,false);
  }
  for(const change of [c=>c.nativeOwner=false,c=>c.nativeImportSource.running=true,c=>c._nativeImportContext={}]) {
    const c=harness();change(c);assert.equal(c.startNativeImportText('private'),false);
  }
  const c=harness();c.startNativeImportText('private');c.nativeSnapshot.revision++;
  c.nativeImportPreview.running=false;c.finishNativeImportPreview(0,frame());
  assert.equal(c.ready.length,0);assert.equal(c.nativeImportCode,'stale');
});
test('cancel clears retained private preview context and rejects late completion',()=>{
  const c=harness();c.startNativeImportText('private');const retained=c._nativePreviewContext;
  c.cancelNativeImport();assert.equal(retained.input,'');
  c.nativeImportPreview.running=false;c.finishNativeImportPreview(0,frame());
  assert.equal(c.ready.length,0);assert.equal(c.nativePending,null);
});
function bundle(accepted=2) { return {version:1,kind:'bundle',counts:{accepted,duplicates:1,skipped:1},previewFingerprint:'a'.repeat(64)}; }
test('bundle preview accepts bounded counts only, never arbitrary private projection',()=>{
  assert.equal(parser.parseImportPreview(frame(bundle()),4).counts.accepted,2);
  for (const change of [r=>r.counts.accepted=-1,r=>r.counts.accepted=257,r=>r.counts.skipped=1024,
    r=>r.counts.duplicates=1.5,r=>r.counts.private='secret',r=>r.previewFingerprint='private',
    r=>r.extra='secret',r=>r.counts={accepted:0,duplicates:0,skipped:0}]) {
    const r=bundle();change(r);assert.equal(parser.parseImportPreview(frame(r),4),null);
  }
});
test('entry clipboard and file bundle preview are read-only; cancel clears secrets',()=>{
  for (const kind of ['entry','clipboard','file']) {
    const c=harness(), before=JSON.stringify(c.nativeSnapshot);
    if(kind==='entry') c.startNativeImportText('private\nbundle'); else sourced(c,'private\nbundle',kind);
    c.nativeImportPreview.running=false;c.finishNativeImportPreview(0,frame(bundle()));
    assert.equal(c.bundleReady,1);assert.equal(c.ready.length,0);assert.equal(c.subscriptionReady.length,0);
    assert.equal(c.nativePending,null);assert.equal(c.confirmNativeImport('No'),false);
    assert.equal(JSON.stringify(c.nativeSnapshot),before);
    const context=c._nativeImportContext;c.cancelNativeImport();assert.equal(context.input,'');
    assert.equal(c.nativeBundlePreview,null);assert.equal(c.confirmNativeBundle(),false);
  }
});
test('bundle confirmation binds exact private input and fingerprint only through stdin',()=>{
  const c=harness();c.startNativeImportText('private\nbundle');
  c.nativeImportPreview.running=false;c.finishNativeImportPreview(0,frame(bundle()));
  assert(c.confirmNativeBundle());
  assert.equal(c.nativePending.action,'profile-bundle-import');
  assert.equal(c.actionTransport.request.input,'a'.repeat(64)+'\nprivate\nbundle');
  assert.equal(c.nativeActionProcess.command.length,6);
  assert(!JSON.stringify(c.nativeActionProcess.command).includes('private'));
  assert.equal(c.nativeBundlePreview,null);assert.equal(c._nativeImportContext,null);
  const saved=JSON.stringify(c.actionTransport.request);transportExited(c);c.nativeOutcomeUnknown=true;
  assert(c.reconcileNativeAction());assert.equal(JSON.stringify(c.actionTransport.request),saved);
  const response=JSON.stringify({api:'omavless.control',version:1,id:'save',ok:true,revision:5,
    result:{schemaVersion:1,instanceId:c.actionTransport.request.instanceId,operationId:c.nativePending.operationId,action:'profile-bundle-import',applied:true}});
  assert.equal(parser.parseAction(response,c.actionTransport.request).ok,true);
});
test('bundle stale epoch/revision, unknown state and no-new preview refuse writes',()=>{
  for (const change of [c=>c.nativeSnapshot.revision++,c=>c.nativeSnapshot.instanceId='new',
    c=>c.nativeOutcomeUnknown=true,c=>c.nativeBundlePreview.accepted=0]) {
    const c=harness();c.startNativeImportText('private');c.nativeImportPreview.running=false;
    c.finishNativeImportPreview(0,frame(bundle()));change(c);
    assert.equal(c.confirmNativeBundle(),false);assert.equal(c.nativePending,null);
  }
});
test('Panel subscribes to import presentation signals and opens its prompts',()=>{
  const source=fs.readFileSync(path.join(__dirname,'../plugin/Panel.qml'),'utf8');
  assert.match(source,/Connections\s*\{\s*target: vless\.imports[\s\S]*?onProfileReady\(kind, suggestedName\)[\s\S]*?root\.beginImport\(kind, suggestedName\)/);
  assert.match(source,/onBundleReady\(\)[\s\S]*?bundleImportPrompt\.open\(\)/);
  assert(source.includes('bundleImportPrompt.visible'));
});
test('private direct entry starts masked and clears reveal on every close',()=>{
  const source=fs.readFileSync(path.join(__dirname,'../plugin/ImportEntryPrompt.qml'),'utf8');
  assert(source.includes('property bool revealed: false'));
  assert(source.includes('opacity: prompt.revealed ? 1 : 0'));
  assert(source.includes('revealed = false'));
  assert(source.includes('visible: !prompt.revealed'));
  assert(source.includes('entry.cancelPaste()'));
});
test('unavailable import explains cancellation and disabled Review is visibly inactive',()=>{
  const source=fs.readFileSync(path.join(__dirname,'../plugin/ImportEntryPrompt.qml'),'utf8');
  assert(source.includes('objectName: "omavlessImportUnavailable"'));
  assert(source.includes('visible: !prompt.available'));
  const start=source.indexOf('            id: review')>=0 ? source.indexOf('            id: review') : source.indexOf('id: review');
  assert(source.slice(start).includes('opacity: enabled ? 1 : 0.45'));
});
test('entry navigation handles both reverse key representations without activation',()=>{
  const source=fs.readFileSync(path.join(__dirname,'../plugin/ImportEntryPrompt.qml'),'utf8');
  const start=source.indexOf('  function navigateEntry('), end=source.indexOf('\n  }',start)+4;
  assert(start>=0 && end>start,'production entry navigation function');
  for (const enabled of [false,true]) for (const revealed of [false,true]) {
    const focused=[];
    const target=name=>({forceActiveFocus:reason=>focused.push([name,reason])});
    const c=vm.createContext({visible:true,revealed,Qt:{Key_Tab:1,Key_Backtab:2,ShiftModifier:4,TabFocusReason:10,BacktabFocusReason:11},
      reveal:target('reveal'),cancel:target('cancel'),review:{...target('review'),enabled}});
    vm.runInContext(source.slice(start,end),c);
    for (const [key,modifiers,back] of [[1,0,false],[1,4,true],[2,0,true],[2,4,true]]) {
      const event={key,modifiers,accepted:false}; c.navigateEntry(event);
      assert(event.accepted);
      assert.deepEqual(focused.pop(),[back?(enabled?'review':'cancel'):'reveal',back?11:10]);
    }
    for (const key of [3,4,5]) {
      const event={key,modifiers:4,accepted:false}; c.navigateEntry(event);
      assert(!event.accepted); assert.equal(focused.length,0,'editing/Return/Escape unchanged');
    }
    c.visible=false; const event={key:1,modifiers:4,accepted:false}; c.navigateEntry(event);
    assert(!event.accepted); assert.equal(focused.length,0,'hidden dialog has no navigation');
  }
  const entry=source.slice(source.indexOf('            id: entry'),source.indexOf('          Rectangle {',source.indexOf('            id: entry')));
  assert(entry.includes('KeyNavigation.priority: KeyNavigation.AfterItem'));
  assert(entry.includes('Keys.priority: Keys.BeforeItem'));
  assert(entry.includes('Keys.onPressed: function(event) { prompt.navigateEntry(event) }'));
});
console.log(`${count} native import tests passed`);
