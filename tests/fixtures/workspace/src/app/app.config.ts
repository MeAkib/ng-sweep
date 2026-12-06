import { ApplicationConfig } from '@angular/core';
import { provideRouter, withComponentInputBinding } from '@angular/router';
import { routes } from './app.routes';
import { AnalyticsService } from './shared/analytics.service';
export const appConfig: ApplicationConfig = {
  // Provided but never injected anywhere: should be reported.
  providers: [provideRouter(routes, withComponentInputBinding()), AnalyticsService],
};
