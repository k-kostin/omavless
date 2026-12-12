// SPDX-License-Identifier: MIT
const assert = require('node:assert/strict');
const fs = require('node:fs');
const vm = require('node:vm');
const source = fs.readFileSync(__dirname + '/../plugin/Panel.qml', 'utf8');
{
  const prompt = fs.readFileSync(__dirname + '/../plugin/RoutingToolsPrompt.qml', 'utf8');
  const button = prompt.slice(prompt.indexOf('id: addButton'), prompt.indexOf('visible: !prompt.loading'));
  const click = button.match(/onClicked: (\{[\s\S]*?\n              \})|onClicked: ([^\n]*)/);
  const ctx = vm.createContext({ruleField:{text:'invalid but retained'},prompt:{
    matchChoice:'suffix',actionChoice:'proxy',addRule:()=>false,submitRule:()=>false}});
  vm.runInContext(click[1] || click[2],ctx);
  assert.equal(ctx.ruleField.text,'invalid but retained');
  Object.assign(ctx,{busy:false,matchChoice:'suffix',actionChoice:'proxy',submittedRule:null});
  ctx.addRule=(...args)=>{ctx.request=args};
  for (const name of ['submitRule','trackRule','completeRule']) {
    const start=prompt.indexOf('  function '+name+'(');
    vm.runInContext(prompt.slice(start,prompt.indexOf('\n  }',start)+4),ctx);
  }
  ctx.submitRule();
  assert.deepEqual(ctx.request,['suffix','proxy','invalid but retained']);
  ctx.trackRule('operation','suffix','proxy','invalid but retained');
  assert.equal(ctx.ruleField.text,'invalid but retained');
  ctx.completeRule('other-operation');
  assert.equal(ctx.ruleField.text,'invalid but retained');
  ctx.completeRule('operation');
  assert.equal(ctx.ruleField.text,'');
}
const calls = [];
const c = vm.createContext({
  nativeRoutingPresetSwitchMode:false,
  vless: {nativeOwner:true, nativeCanAct:true, nativeOutcomeUnknown:false, nativeSnapshot:{routing:{storedPreset:''}},
    routing:{preset:''},loadCustomRules:()=>calls.push('load'), useRoutingPreset:(...args)=>calls.push(args),
    requestNativeAction:(...args)=>calls.push(args)},
  routingToolsPrompt:{openTools:()=>calls.push('open'),dismiss:()=>calls.push('dismiss')},
  routingPresetPrompt:{openWith:(id)=>calls.push(['preset-open',id]),dismiss:()=>calls.push('preset-dismiss')},
  Qt:{callLater:()=>{}},keyCatcher:{forceActiveFocus:()=>{}}
});
c.root=c;
for (const name of ['openRoutingTools','closeRoutingTools','requestRoutingMode','applyFirstRoutingPreset']) {
  const start=source.indexOf('  function '+name+'('), end=source.indexOf('\n  }',start)+4;
  assert(start>=0&&end>start);
  vm.runInContext(source.slice(start,end),c);
}
c.openRoutingTools();
assert.deepEqual(calls.splice(0),['open','load']);
c.closeRoutingTools();
assert.deepEqual(calls.splice(0),['dismiss']);
{
  const rule = source.split('\n').find(line=>line.includes('id: nativeRule;'));
  vm.runInContext(rule.match(/onClicked: (.*) \}$/)[1],c);
  assert.deepEqual(calls.splice(0),[['preset-open','']]);
}
c.applyFirstRoutingPreset('china-cn-direct');
assert.deepEqual(calls.splice(0),['preset-dismiss',['china-cn-direct',false]]);
c.vless.nativeSnapshot.routing.storedPreset='china-cn-direct';
c.requestRoutingMode('rule');
assert.deepEqual(calls.splice(0),[['mode','','rule']]);
c.applyFirstRoutingPreset('iran-ir-direct');
assert.deepEqual(calls.splice(0),['preset-dismiss',['iran-ir-direct',true]]);
c.vless.nativeOutcomeUnknown=true;
assert.equal(c.requestRoutingMode('rule'),false);
assert.equal(calls.length,0);
c.vless.nativeOwner=false;c.vless.nativeCanAct=false;
c.applyFirstRoutingPreset('roscomvpn-default');
assert.deepEqual(calls.splice(0),['preset-dismiss']);assert.equal(c.requestRoutingMode('rule'),false);
assert.match(source,/nativeRoutingToolsVisible: root.opened && routingToolsPrompt.visible/);
assert.match(source,/refreshAvailable: false/);
assert(source.includes('rulesUpdatedLabel: root.textFor("settings.rules_automatic")'));
assert.match(source,/nativeRoutingPresetSetting\.focusTarget, nativeDnsDefault, nativeDnsGoogle, nativeDnsCloudflare\]\.concat\(recordedTrafficSetting\.focusTargets,\s+\[nativeRoutingToolsSetting\.focusTarget/);
assert.match(source,/errorText: vless.nativeRoutingErrorCode !== "" \? root.textFor\(vless.nativeRoutingErrorCode\)/);
assert.match(source,/accepted: selectedPreset !== "" && vless.nativeCanAct && !vless.nativeOutcomeUnknown/);
console.log('native routing panel: 9 checks passed');
