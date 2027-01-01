const HOST = 'io.github.l41n_pr0t0.knit';
const status = document.getElementById('status');
const list = document.getElementById('devices');

async function ask(message) {
  let answer;
  try {
    answer = await chrome.runtime.sendNativeMessage(HOST, message);
  } catch {
    throw new Error('Run "knit browser on" in a terminal first.');
  }
  if (answer.error) throw new Error(answer.error);
  return answer;
}

async function send(device, url) {
  list.replaceChildren();
  const { queued } = await ask({ device: device.id, url });
  status.textContent = queued ? `${device.name} gets it when it is back` : `Sent to ${device.name}`;
}

const fail = (e) => { status.textContent = e.message; };

async function start() {
  const [tab] = await chrome.tabs.query({ active: true, currentWindow: true });
  if (!/^https?:\/\//i.test(tab?.url ?? '')) throw new Error('Only web pages can be sent');
  const { devices } = await ask({});
  if (!devices.length) throw new Error('Pair a phone in Knit first');
  if (devices.length === 1) return send(devices[0], tab.url);
  status.textContent = 'Open on';
  devices.sort((a, b) => b.reachable - a.reachable);
  list.replaceChildren(...devices.map((d) => {
    const b = document.createElement('button');
    b.textContent = d.name;
    b.onclick = () => send(d, tab.url).catch(fail);
    return b;
  }));
}

start().catch(fail);
