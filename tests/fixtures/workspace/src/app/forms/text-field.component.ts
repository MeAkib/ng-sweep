import { Component, forwardRef, input } from '@angular/core';
import { NG_VALUE_ACCESSOR } from '@angular/forms';
import { BaseInputDirective } from './base-input.directive';
@Component({
  selector: 'app-text-field',
  template: '<input [disabled]="disabled" />',
  providers: [{ provide: NG_VALUE_ACCESSOR, useExisting: forwardRef(() => TextFieldComponent), multi: true }],
})
export class TextFieldComponent extends BaseInputDirective { label = input(''); }
