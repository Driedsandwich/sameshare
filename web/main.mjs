import { TESTNET, waitUntil } from '../cli/src/chain.mjs';
import { UNIT, explain, formatAmount, openPool } from '../cli/src/pool.mjs';
import { HOLDERS, PRICE, compare, openStory } from '../cli/src/story.mjs';
import { tools } from '../cli/src/tools.mjs';
import record from '../artifacts/testnet.json';

const OPEN_POOL = record.contracts.window;
const $ = (selector) => document.querySelector(selector);
const dollars = (units) => `$${formatAmount(units)}`;
/** Two decimals, rounded down as the contract does. */
const brief = (text) => /^\d+(\.\d{1,2})?/.exec(text)[0];
const total = HOLDERS.reduce((sum, holder) => sum + holder.shares, 0n);
const part = (some, whole) => Number((some * 10_000n) / whole) / 10_000;

/** The slider counts shares; the contract is offered the cash that pays for them. */
const offered = () => BigInt($('#cash').value) * PRICE;

function element(tag, properties = {}, ...children) {
  const node = Object.assign(document.createElement(tag), properties);
  node.append(...children);
  return node;
}

// --- the comparison -------------------------------------------------------

function holderColumn({ name, shares }) {
  const column = element('div', { className: 'holder' },
    element('span', { className: 'asked', textContent: `wants ${shares / UNIT}` }),
    element('div', { className: 'vessel' }, element('i')),
    element('b', { className: 'paid' }),
    element('span', { className: 'for' }),
    element('span', { className: 'who', textContent: name.replace('Broker client', 'Client') }));
  column.style.setProperty('--asked', shares / UNIT);
  return column;
}

for (const id of ['race', 'same']) $(`#${id} .holders`).append(...HOLDERS.map(holderColumn));
const level = element('div', { className: 'level' }, element('b'));
$('#same .holders').append(level);

function show(column, { sold, cash }, asked) {
  column.style.setProperty('--part', part(sold, asked));
  column.querySelector('.paid').textContent = dollars(cash);
  column.querySelector('.for').textContent = `${Number(formatAmount(sold))} shares`;
}

function drawComparison() {
  const cash = offered();
  for (const [i, { shares, race, same }] of compare(cash).entries()) {
    show($('#race .holders').children[i], race, shares);
    show($('#same .holders').children[i], same, shares);
  }
  const filled = part((cash * UNIT) / PRICE, total);
  level.style.setProperty('--part', filled);
  level.classList.toggle('high', filled > .8);
  level.firstChild.textContent = `${Math.round(filled * 100)}% each`;
  $('#covered').textContent = $('#cash').value;
  $('#money').textContent = dollars(cash);
}

// --- the run on testnet ---------------------------------------------------

const STEPS = ['Accounts and contracts', 'Three people ask', 'The cutoff passes', 'One settlement pays all'];

function progress() {
  const items = STEPS.map((title) => element('li', {}, element('b', { textContent: title }), element('span')));
  $('#steps').replaceChildren(...items);
  $('#steps').hidden = false;
  let now = -1;
  return {
    start(index) {
      if (now >= 0) items[now].dataset.state = 'done';
      now = index;
      if (items[now]) items[now].dataset.state = 'now';
    },
    say(text) { items[now].querySelector('span').textContent = text; },
    link(label, hash) {
      items[now].append(element('a', { href: `${TESTNET.explorer}/tx/${hash}`, target: '_blank', rel: 'noopener', textContent: label }));
    },
  };
}

async function runOnTestnet(cash, steps) {
  steps.start(0);
  const story = await openStory({ period: 86_400, grace: 3600, firstCutoffIn: 60 }, {
    log: (line) => line.startsWith('3.') && steps.start(1),
    note: (label, hash) => steps.link(label, hash),
  });
  const pool = await openPool(story.window.id, story.manager);
  steps.start(2);
  await waitUntil(Number((await pool.current()).cutoff), (seconds) => steps.say(`${seconds} seconds left`));
  steps.say('Requests are closed.');
  steps.start(3);
  const settled = await pool.settle(PRICE, cash);
  steps.link('settlement', settled.hash);
  const paid = [];
  for (const person of story.people) {
    const claim = await pool.claim(person.holder);
    steps.link(`payout to ${person.name}`, claim.hash);
    paid.push(claim.result);
  }
  steps.start(4);
  return { id: story.window.id, short: settled.result.short, promised: settled.result.promised, paid };
}

function outcome(cash, { id, short, promised, paid }) {
  const expected = compare(cash).map(({ same }) => same.cash);
  const matches = paid.every((amount, i) => amount === expected[i]);
  return [
    element('b', { textContent: `The contract paid ${paid.map(formatAmount).join(', ')} in testnet XLM. ` }),
    matches ? 'That is the chart above, to the last decimal. ' : 'That is not what the chart above says. ',
    short ? `The fund had promised to redeem ${promised / UNIT} shares, so this window is marked short on the ledger. ` : '',
    element('a', { href: `${TESTNET.explorer}/contract/${id}`, target: '_blank', rel: 'noopener', textContent: 'See the contract' }),
  ];
}

$('#run').addEventListener('click', async () => {
  const controls = [$('#run'), $('#cash')];
  const cash = offered();
  const box = $('#outcome');
  controls.forEach((control) => { control.disabled = true; });
  $('#run').textContent = 'Running on testnet…';
  box.hidden = true;
  try {
    box.replaceChildren(...outcome(cash, await runOnTestnet(cash, progress())));
  } catch (error) {
    box.textContent = `The run stopped: ${explain(error)}. Testnet is sometimes busy, and running it again starts fresh.`;
  }
  box.hidden = false;
  controls.forEach((control) => { control.disabled = false; });
  $('#run').textContent = 'Run it again';
});

// --- the open pool --------------------------------------------------------

function fact(term, value) {
  return element('div', {}, element('dt', { textContent: term }), element('dd', { textContent: value }));
}

async function askPool() {
  const { shares, cash } = Object.fromEntries(new FormData($('#quote')));
  const button = $('#quote button');
  button.disabled = true;
  try {
    const answer = await tools.quote.run({ pool: OPEN_POOL, shares, cash });
    const result = answer.if_this_cash_is_offered;
    $('#answer').replaceChildren(
      fact('You receive', `$${brief(result.you_receive)}`),
      fact('Part of your request', `${result.fill_percent}%`),
      fact('Shares that wait for the next window', brief(result.rolls_to_next_window)),
    );
  } catch (error) {
    $('#answer').replaceChildren(element('div', { className: 'error', textContent: `No answer: ${explain(error)}` }));
  }
  button.disabled = false;
}

$('#quote').addEventListener('submit', (event) => { event.preventDefault(); askPool(); });
$('[data-explorer]').href = `${TESTNET.explorer}/contract/${OPEN_POOL}`;
$('#cash').addEventListener('input', drawComparison);
drawComparison();
askPool();
