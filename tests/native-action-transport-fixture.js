// SPDX-License-Identifier: MIT
const assert = require('node:assert/strict');
const vm = require('node:vm');

// Model only the QML property publication for the remaining Node tests.
// Real Process behavior is covered by the offscreen Service test.
function bindNativeTransport(context, source, inFlight = false) {
  context.actionTransport = {request:context.nativePending || null, inFlight};
  const match=source.match(/readonly property var nativePending: ([\s\S]*?)\n  property string nativeActionCode:/);
  assert(match);
  const projection = new vm.Script('('+match[1]+')');
  let previous, view;
  Object.defineProperty(context, 'nativePending', {
    configurable:true,
    get() {
      if (previous !== context.actionTransport.request) {
        previous = context.actionTransport.request;
        view = projection.runInContext(context);
      }
      return view;
    },
    set(value) { context.actionTransport.request = value; }
  });
  context.root=context;
  for (const name of ['submit','launch']) {
    const start=source.indexOf('    function '+name+'('),end=source.indexOf('\n    }',start)+6;
    assert(start>=0&&end>start,name);
    context.actionTransport[name]=vm.runInContext('('+source.slice(start,end)+')',context);
  }
}

function transportExited(context) {
  context.actionTransport.inFlight = false;
  context.nativeActionProcess.running = false;
}

module.exports = {bindNativeTransport,transportExited};
