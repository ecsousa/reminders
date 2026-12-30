const fs = require('fs');
const path = require('path');
const HtmlWebpackPlugin = require('html-webpack-plugin');
const webpack = require('webpack');

const PUBLIC_ICON_FILES = [
  'favicon.png',
  'favicon.ico',
  'apple-touch-icon.png'
];

class CopyPublicIconsPlugin {
  apply(compiler) {
    compiler.hooks.thisCompilation.tap('CopyPublicIconsPlugin', (compilation) => {
      compilation.hooks.processAssets.tap(
        {
          name: 'CopyPublicIconsPlugin',
          stage: webpack.Compilation.PROCESS_ASSETS_STAGE_ADDITIONAL
        },
        () => {
          for (const filename of PUBLIC_ICON_FILES) {
            const filePath = path.resolve(__dirname, 'public', filename);
            compilation.fileDependencies.add(filePath);
            compilation.emitAsset(filename, new webpack.sources.RawSource(fs.readFileSync(filePath)));
          }
        }
      );
    });
  }
}

module.exports = (env, argv) => {
  const isDev = argv.mode === 'development';

  return {
    entry: './src/index.tsx',
    output: {
      path: path.resolve(__dirname, 'dist'),
      filename: isDev ? 'bundle.js' : 'assets/bundle.[contenthash:8].js',
      publicPath: '/',
      clean: true
    },
    module: {
      rules: [
        {
          test: /\.(js|jsx|ts|tsx)$/,
          exclude: /node_modules/,
          use: {
            loader: 'babel-loader',
            options: {
              envName: isDev ? 'development' : 'production'
            }
          }
        },
        {
          test: /\.css$/,
          use: ['style-loader', 'css-loader']
        }
      ]
    },
    plugins: [
      new HtmlWebpackPlugin({
        template: './public/index.html'
      }),
      new CopyPublicIconsPlugin(),
      new webpack.DefinePlugin({
        'process.env.REACT_APP_VERSION': JSON.stringify(process.env.REACT_APP_VERSION)
      })
    ],
    devServer: {
      port: 3000,
      historyApiFallback: true,
      hot: true,
      proxy: [
        {
          context: ['/api', '/auth'],
          target: 'http://localhost:8080'
        }
      ]
    },
    resolve: {
      extensions: ['.js', '.jsx', '.ts', '.tsx']
    }
  };
};
