import { Routes } from '@angular/router';
import { HomeComponent } from './routes/home.component';
import { AuthGuard } from './shared/auth.guard';
export const routes: Routes = [
  { path: '', component: HomeComponent },
  { path: 'settings', canActivate: [AuthGuard], loadComponent: () => import('./routes/settings.component').then(m => m.SettingsComponent) },
  { path: 'profile', loadComponent: () => import('./routes/profile.component') },
];
