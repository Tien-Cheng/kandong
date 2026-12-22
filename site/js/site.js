// The sentence: press a stop and the train goes there.
const line = document.querySelector('.line');
if (line) {
  const words = [...line.querySelectorAll('.word')];
  const board = document.querySelector('.board');
  line.setAttribute('role', 'radiogroup');
  line.setAttribute('aria-label', 'A Chinese sentence. Choose a word to see what it means.');
  board.querySelector('.hint').hidden = false;
  for (const w of words) {
    const start = w.classList.contains('start');
    w.setAttribute('role', 'radio');
    w.setAttribute('aria-label', w.dataset.name);
    w.setAttribute('aria-checked', start);
    w.tabIndex = start ? 0 : -1;
  }
  const train = document.createElement('span');
  train.className = 'train';
  line.append(train);

  const park = () => {
    const word = line.querySelector('[aria-checked=true]');
    const ring = word.querySelector('.ring').getBoundingClientRect();
    const box = word.getBoundingClientRect();
    const home = line.getBoundingClientRect();
    const width = Math.max(box.width - 6, ring.width + 30);
    const inset = (box.width - width) / 2;
    train.style.width = `${width}px`;
    train.style.transform = `translate(${box.left - home.left + inset}px, ${ring.top + ring.height / 2 - home.top - train.offsetHeight / 2}px)`;
  };

  const choose = (word) => {
    for (const w of words) {
      w.setAttribute('aria-checked', w === word);
      w.tabIndex = w === word ? 0 : -1;
    }
    board.querySelector('.now b').textContent = [...word.querySelectorAll('.stop b')].map((b) => b.textContent).join('');
    board.querySelector('.now span').replaceChildren(...[...word.querySelectorAll('.stop i')].map((i) => {
      const s = document.createElement('span');
      s.className = i.className;
      s.textContent = i.textContent;
      return s;
    }).flatMap((s, n) => (n ? [' ', s] : [s])));
    board.querySelector('.means').textContent = word.dataset.means;
    board.querySelector('.level').textContent = word.dataset.level;
    park();
  };

  line.addEventListener('click', (e) => {
    const word = e.target.closest('.word');
    if (!word) return;
    choose(word);
    word.focus({ preventScroll: true });
  });
  line.addEventListener('keydown', (e) => {
    const step = { ArrowRight: 1, ArrowDown: 1, ArrowLeft: -1, ArrowUp: -1 }[e.key];
    if (!step) return;
    e.preventDefault();
    const next = words[(words.indexOf(document.activeElement) + step + words.length) % words.length];
    next.focus();
    choose(next);
  });

  park();
  new ResizeObserver(park).observe(line);
  document.fonts.ready.then(park);
}

// Download buttons open the install page, which starts the download itself.
const status = document.querySelector('.status');
if (status) {
  const isMac = /Mac/.test(navigator.platform) && navigator.maxTouchPoints < 2;
  const asked = new URLSearchParams(location.search).has('download');
  if (!isMac) {
    status.textContent = 'Kandong is a Mac app. Open this page on your Mac to install it.';
  } else if (asked) {
    status.textContent = 'Your download is starting. If it doesn’t, click Download.';
    history.replaceState(null, '', location.pathname); // so a reload doesn't download it again
    location.href = document.querySelector('.direct').href;
  }
}
