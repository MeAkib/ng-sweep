import { Pipe, PipeTransform } from '@angular/core';
@Pipe({ name: 'legacyCurrency' })
export class LegacyCurrencyPipe implements PipeTransform { transform(v: number) { return v; } }
