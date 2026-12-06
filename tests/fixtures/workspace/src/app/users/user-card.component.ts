import { Component, EventEmitter, Input, Output, input, model, output } from '@angular/core';
@Component({
  selector: 'app-user-card',
  template: `<div class="card">{{ user().name }}</div>`,
})
export class UserCardComponent {
  user = input.required<{ name: string }>();
  size = input<'sm' | 'lg'>('sm');          // never bound: unused-input
  expanded = model(false);
  selected = output<number>();
  hovered = output<number>();               // never bound: unused-output
  @Input('cardTheme') theme = 'light';      // never bound: unused-input (alias)
  @Output() removed = new EventEmitter();   // never bound: unused-output
}
