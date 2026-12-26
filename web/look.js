'use strict';

const daylight = matchMedia('(prefers-color-scheme: light)');
const looks = () => localStorage.getItem('look') ?? 'dark';

function wear() {
  const light = looks() === 'light' || (looks() === 'device' && daylight.matches);
  document.documentElement.dataset.look = light ? 'light' : 'dark';
  document.querySelector('meta[name=theme-color]').content = light ? '#ffffff' : '#000000';
}
daylight.addEventListener('change', wear);
wear();
