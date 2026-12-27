const strip = document.querySelector<HTMLElement>('#shots')!;
const arrows = document.querySelectorAll<HTMLButtonElement>('.arrow');
const dialog = document.querySelector('dialog')!;
const preview = dialog.querySelector('img')!;

function updateButtons() {
  arrows[0].disabled = strip.scrollLeft < 1;
  arrows[1].disabled = strip.scrollLeft + strip.clientWidth >= strip.scrollWidth - 1;
}
strip.addEventListener('scroll', updateButtons);
new ResizeObserver(updateButtons).observe(strip);
arrows.forEach((button, index) => {
  button.hidden = false;
  button.onclick = () => {
    const [first, second] = strip.querySelectorAll('figure');
    strip.scrollBy({
      left: (index ? 1 : -1) * (second.offsetLeft - first.offsetLeft),
      behavior: matchMedia('(prefers-reduced-motion: reduce)').matches ? 'instant' : 'smooth',
    });
  };
});
strip.querySelectorAll('a:not(:has(video))').forEach(link => {
  link.onclick = event => {
    if (event.metaKey || event.ctrlKey || event.shiftKey || event.altKey) return;
    event.preventDefault();
    preview.hidden = false;
    preview.src = link.href;
    preview.alt = link.querySelector('img')!.alt;
    dialog.querySelector('#caption')!.textContent = link.nextElementSibling!.textContent;
    dialog.showModal();
  };
});
dialog.onclick = event => {
  if (event.target === dialog) dialog.close();
};

const demo = document.querySelector<HTMLVideoElement>('#demo')!;
const toggle = document.querySelector<HTMLButtonElement>('#toggle')!;
const player = dialog.querySelector('video')!;
const reduced = matchMedia('(prefers-reduced-motion: reduce)');
let autoplay = !reduced.matches;
let visible = false;

function syncDemo() {
  if (autoplay && visible && !dialog.open && !document.hidden) {
    demo.play().catch(() => { /* Playback can require a user gesture. */ });
  } else {
    demo.pause();
  }
}
demo.onplaying = () => { toggle.textContent = 'Pause demo'; };
demo.onpause = () => { toggle.textContent = 'Play demo'; };
toggle.hidden = false;
toggle.onclick = () => {
  autoplay = demo.paused;
  syncDemo();
};
reduced.onchange = () => {
  if (reduced.matches) {
    autoplay = false;
    player.pause();
    syncDemo();
  }
};
new IntersectionObserver(([entry]) => {
  visible = entry.isIntersecting;
  syncDemo();
}).observe(demo);
document.addEventListener('visibilitychange', syncDemo);

demo.closest('a')!.onclick = event => {
  if (event.metaKey || event.ctrlKey || event.shiftKey || event.altKey) return;
  event.preventDefault();
  preview.hidden = true;
  player.hidden = false;
  player.poster = demo.poster;
  player.src = demo.src;
  player.currentTime = demo.currentTime;
  dialog.querySelector('#caption')!.textContent = demo.closest('figure')!.querySelector('figcaption span')!.textContent;
  dialog.showModal();
  syncDemo();
  if (autoplay) player.play().catch(() => {});
};
dialog.onclose = () => {
  player.pause();
  player.hidden = true;
  syncDemo();
};
