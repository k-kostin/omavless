// SPDX-License-Identifier: MIT
// Closed synthetic transport for the QML flow test. No host services or network.
import fs from 'node:fs';
import {response,revision} from '../marketplace-visual/backend.mjs';

const [command,...args] = process.argv.slice(2);
const trace = process.env.OVT_NATIVE_FLOW_TRACE;
const gate = trace + '-stop';
const [instanceId,value,operationId] = args;
const frame = (result, at=revision) => ({api:'omavless.control',version:1,id:'fixture',ok:true,revision:at,result});
const record = (input) => fs.appendFileSync(trace, JSON.stringify({command,args,input})+'\n');
const print = (value) => process.stdout.write(JSON.stringify(value)+'\n');
const delay = (ms) => new Promise(resolve=>setTimeout(resolve,ms));
const expect = (condition) => {
  if (condition) return;
  process.stderr.write('fixture request mismatch\n');
  process.exit(99);
};
switch (command) {
  case 'cleanup-runtime':
    expect(args.length===0);record();break;
  case 'status':
  case 'native-observation':
    expect(args.length===0);record();print(response(command));break;
  case 'native-import-path':
    expect(args.length===0);
    {
      const input=fs.readFileSync(0,'utf8');
      record(input);expect(input==='/synthetic/profile.txt');
    }
    process.stdout.write('synthetic-private-profile');break;
  case 'native-import-clipboard':
    expect(args.length===0);record();process.stdout.write('synthetic-private-profile');break;
  case 'native-import-preview': {
    expect(args.length===0);
    const input=fs.readFileSync(0,'utf8');
    record(input);expect(input==='synthetic-private-profile');
    print(frame({version:1,kind:'profile',profile:{
      version:1,protocol:'vless',server:'192.0.2.1',port:443,transport:'tcp',security:'tls',
      sni:'',flow:'',insecure:false,advancedXhttp:false,experimental:false,experimentalFeatures:[],
      compatibilityNote:'',credentialHint:'••••1234',suggestedName:'Synthetic preview'
    }}));
    break;
  }
  case 'native-profile-import': {
    expect(args.length===3&&instanceId==='marketing-demo'&&value===String(revision));
    const input=fs.readFileSync(0,'utf8');
    const before=fs.readFileSync(trace,'utf8').trim().split('\n').map(line=>JSON.parse(line))
      .filter(event=>event.command===command);
    record(input);expect(input==='Synthetic saved\nsynthetic-private-profile');
    if (!before.length) process.exitCode=73;
    else {
      expect(before.length===1 && before[0].args[2]===operationId && before[0].input===input);
      print(frame({schemaVersion:1,instanceId,operationId,action:'profile-import',applied:true},revision+1));
    }
    break;
  }
  case 'native-startup-capabilities': {
    expect(args.length===0);
    const previous=fs.readFileSync(trace,'utf8').trim().split('\n').map(line=>JSON.parse(line))
      .filter(event=>event.command===command).length;
    record();
    const method=previous ? 'subscriptions.refresh_selected' : 'subscriptions.refresh_all';
    print(frame({runtimeOwnership:true,mutations:true,methods:[method]}));
    break;
  }
  case 'native-subscriptions-refresh-selected': {
    const [instance,operation,subscription,base] = args;
    expect(args.length===4&&instance==='marketing-demo'&&subscription==='demo-subscription'&&base===String(revision));
    const previous=fs.readFileSync(trace,'utf8').trim().split('\n').map(line=>JSON.parse(line))
      .filter(event=>event.command===command).length;
    record();
    const common={instanceId:instance,operationId:operation,method:'subscriptions.refresh_selected',
      baseRevision:revision,cancelRequested:false,error:null};
    const result=previous
      ? {...common,state:'running',outcomeRevision:null,progress:{completed:0,total:1},cancellable:true}
      : {...common,state:'succeeded',outcomeRevision:revision+1,progress:{completed:1,total:1},cancellable:false,
        importSummary:{accepted:1,duplicates:0,skipped:0,skipReasons:{}}};
    print(frame({operation:result},previous ? revision : revision+1));
    break;
  }
  case 'native-operation-cancel':
    expect(args.length===2&&instanceId==='marketing-demo');
    record();
    print(frame({accepted:true,operation:{instanceId,operationId:value,method:'subscriptions.refresh_selected',
      state:'cancelled',baseRevision:revision,outcomeRevision:revision,progress:{completed:0,total:1},
      cancelRequested:true,cancellable:false,error:null}}));
    break;
  case 'native-profile-file':
    expect(args.length===1&&instanceId==='demo-personal');record();
    print(frame({format:'uri',content:'synthetic-export-content'}));
    break;
  case 'native-export-write': {
    expect(args.length===0);
    const input=fs.readFileSync(0,'utf8');
    record(input);expect(input==='/synthetic/destination\nsynthetic-export-content');
    break;
  }
  case 'native-connect': {
    expect(args.length===5&&instanceId==='marketing-demo'&&value===String(revision)
      &&args[3]==='demo-personal'&&args[4]==='rule');
    record();
    // Wait for this fixture's targeted Stop so its original context is live.
    for(let i=0;i<100&&!fs.existsSync(gate);i++) await delay(20);
    expect(fs.existsSync(gate));process.exitCode=73;break;
  }
  case 'native-disconnect':
    expect(args.length===4&&instanceId==='marketing-demo'&&value===String(revision)
      &&args[3]!==operationId);
    record();fs.writeFileSync(gate,'targeted', {mode:0o600});process.exitCode=73;break;
  default:
    process.stderr.write('unexpected fixture command\n');process.exitCode=99;
}
