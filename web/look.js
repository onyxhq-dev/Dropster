'use strict';

function wear(look) {
  document.documentElement.dataset.look = look;
  document.querySelector('meta[name=theme-color]').content = look === 'light' ? '#ffffff' : '#000000';
}
wear(localStorage.getItem('look') === 'light' ? 'light' : 'dark');
