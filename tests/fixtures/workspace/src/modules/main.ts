import { platformBrowserDynamic } from '@angular/platform-browser-dynamic';
import { importProvidersFrom } from '@angular/core';
import { AppModule } from './app.module';
import { ProvidersModule } from './misc.module';

platformBrowserDynamic().bootstrapModule(AppModule);            // kept: bootstrapped
export const extraProviders = importProvidersFrom(ProvidersModule); // kept: importProvidersFrom
