import { Directive, Input, OnInit, input } from '@angular/core';
import { Highlightable } from '@angular/cdk/a11y';
import { ThirdPartyOption } from 'some-menu-lib';

export interface Selectable {
  disabled: boolean;
}

// `disabled` is required by a project interface: not reported. `label` is.
@Directive({ selector: '[appOption]' })
export class OptionDirective implements Selectable, OnInit {
  @Input() disabled = false;
  label = input('');                         // never bound: unused-input
  ngOnInit() {}
}

// `disabled` is required by a known library interface: not reported. `hint` is.
@Directive({ selector: '[appActiveItem]' })
export class ActiveItemDirective implements Highlightable {
  @Input() disabled = false;
  hint = input('');                          // never bound: unused-input
  setActiveStyles() {}
  setInactiveStyles() {}
}

// Interface from an unknown library: its members are unknown, so stay silent.
@Directive({ selector: '[appMenuItem]' })
export class MenuItemDirective implements ThirdPartyOption {
  @Input() value = '';
}
